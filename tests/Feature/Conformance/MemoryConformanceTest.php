<?php

namespace Tests\Feature\Conformance;

use App\Agents\Providers\DynamicProviderResolver;
use App\Agents\Tools\ToolRegistry;
use App\Ai\Agents\OneShotTextAgent;
use App\Domain\Ai\Catalog\AiCatalog;
use App\Domain\Ai\Catalog\ModelInfo;
use App\Domain\Ai\Catalog\ProviderInfo;
use App\Models\AppSetting;
use App\Models\Channel;
use App\Models\ConversationSummary;
use App\Models\Document;
use App\Models\DocumentChunk;
use App\Models\Message;
use App\Models\User;
use App\Services\AgentDocumentService;
use App\Services\Memory\ChunkingService;
use App\Services\Memory\CompactionMemoryExtractor;
use App\Services\Memory\ContextBudget;
use App\Services\Memory\ContextPruner;
use App\Services\Memory\ConversationCompactionService;
use App\Services\Memory\DocumentIndexingService;
use App\Services\Memory\MemoryFlushService;
use App\Services\Memory\MemoryScopeGuard;
use App\Services\Memory\ModelContextRegistry;
use App\Services\Memory\OutputTruncator;
use App\Services\Memory\PromptFrameBuilder;
use App\Services\Memory\RerankingService;
use App\Services\Memory\TokenEstimator;
use App\Services\Memory\ToolResultDeduplicator;
use GuzzleHttp\Promise\PromiseInterface;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Client\Request;
use Illuminate\Support\Carbon;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Laravel\Ai\AiManager;
use Laravel\Ai\Messages\AssistantMessage;
use Laravel\Ai\Messages\ToolResultMessage;
use Laravel\Ai\Responses\Data\ToolResult;
use Tests\TestCase;

/**
 * Records the memory services of app/Services/Memory against deterministic
 * inputs.
 *
 * Each test owns one JSON file under tests/conformance/memory and, by default,
 * checks that the committed file still matches byte for byte. Record mode is
 * explicit so running the PHP suite cannot bless a behaviour change:
 * RECORD_MEMORY=1 vendor/bin/phpunit tests/Feature/Conformance/MemoryConformanceTest.php
 *
 * Nothing recorded depends on local configuration: every memory setting is
 * pinned to the committed defaults, the clock is frozen, random strings are
 * fixed and the one model call is faked. The Rust port
 * (next/crates/memory-core) must reproduce the files unchanged.
 */
final class MemoryConformanceTest extends TestCase
{
    use RefreshDatabase;

    private const DIR = 'tests/conformance/memory';

    private const RECORD = 'RECORD_MEMORY';

    /** Frozen clock for storage paths, circuit breakers and memory log headers. */
    private const NOW = '2026-01-02T03:04:05+00:00';

    /** Stand-in for Str::random() when a tool call id has no safe characters. */
    private const RANDOM = 'rrrrrrrrrrrr';

    /** The model the summary call is routed to; the response is faked. */
    private const SUMMARY_MODEL = 'ollama:unit-summary-model';

    /**
     * Mirrors the committed defaults of config/memory.php, including the
     * values that only configure provider calls, so a developer's .env cannot
     * leak into the recordings.
     */
    private const DEFAULTS = [
        'embedding' => ['provider' => 'openai', 'model' => 'text-embedding-3-small', 'dimensions' => 1536],
        'chunking' => ['max_chunk_size' => 512, 'chunk_overlap' => 64, 'separator' => "\n\n"],
        'collections' => ['default' => 'general', 'per_agent' => true],
        'search' => [
            'default_limit' => 10,
            'max_limit' => 50,
            'hybrid_weights' => ['semantic' => 0.7, 'keyword' => 0.3],
            'min_similarity' => 0.5,
        ],
        'reranking' => ['enabled' => true, 'provider' => 'ollama', 'model' => 'dengcao/Qwen3-Reranker-0.6B:Q8_0', 'top_k' => 10],
        'context_windows' => ['default' => 32_000, 'hard_minimum' => 16_000],
        'budget' => ['warning_ratio' => 0.65, 'blocking_margin_tokens' => 1_024],
        'scope' => ['default' => 'dm_only'],
        'compaction' => [
            'enabled' => true,
            'threshold_ratio' => 0.75,
            'keep_recent_tokens' => 20_000,
            'min_keep_messages' => 3,
            'safety_margin' => 1.2,
            'output_reserve' => 4_096,
            'system_prompt_fallback_reserve' => 10_000,
            'summary_model' => 'anthropic:claude-sonnet-4-5-20250929',
            'summary_max_tokens' => 2_000,
            'circuit_breaker' => ['after_failures' => 3, 'cooldown_minutes' => 30],
            'memory_extraction' => ['enabled' => true, 'max_items' => 8],
        ],
        'conversation' => [],
        'memory_flush' => ['enabled' => true, 'soft_threshold_tokens' => 4_000, 'max_flushes_per_cycle' => 1],
        'pruning' => [
            'enabled' => true,
            'keep_recent_read_results' => 2,
            'min_result_tokens' => 400,
            'min_total_saved_tokens' => 1_000,
        ],
        'tool_results' => ['max_lines' => 2_000, 'max_bytes' => 50_000, 'disk' => 'local', 'path' => 'agent-tool-results'],
    ];

    /**
     * Synthetic AI catalog. The registry only sees context windows, provider
     * order and aliases, so made-up ids keep the vectors free of real models.
     */
    private const CATALOG = [
        [
            'id' => 'north',
            'aliases' => ['NORTH', 'north-ai'],
            'default_context_window' => 64000,
            'models' => [
                'north-1' => ['context_window' => 128000],
                'north-1-mini' => ['context_window' => 64000],
                'north-2-pro' => ['context_window' => 200000],
            ],
        ],
        [
            'id' => 'south',
            'aliases' => [],
            'default_context_window' => 32000,
            'models' => [
                // Same id under a second provider: the first catalog entry wins.
                'north-1' => ['context_window' => 11111],
                'south-small' => ['context_window' => 8000],
                'south-large' => ['context_window' => 32000],
            ],
        ],
        [
            'id' => 'tiny',
            'aliases' => ['t'],
            'default_context_window' => 4096,
            'models' => [
                // Equal Levenshtein distance from a query: the first one wins.
                'beta-x' => ['context_window' => 1000],
                'beta-y' => ['context_window' => 2000],
            ],
        ],
    ];

    /** Tool types the pruning and deduplication recordings resolve. */
    private const TOOL_TYPES = [
        'read_file' => 'read', 'search' => 'read', 'list_files' => 'read', 'grid' => 'read', 'filter' => 'read',
        'count' => 'read', 'exists' => 'read', 'write_file' => 'write', 'send_message' => 'write',
    ];

    private AiManager $ai;

    /** @var array<string, object> */
    private array $gateways;

    protected function setUp(): void
    {
        parent::setUp();
        self::configure();
        $this->travelTo(Carbon::parse(self::NOW));
        Str::createRandomStringsUsing(static fn (int $length): string => str_repeat('r', $length));
        // The compaction runs fake the summary model for one agent class; put
        // the gateway registry back afterwards so later tests see the real one.
        $this->ai = app(AiManager::class);
        $this->gateways = \Closure::bind(fn (): array => $this->fakeAgentGateways, $this->ai, AiManager::class)();
    }

    protected function tearDown(): void
    {
        \Closure::bind(function (array $gateways): void {
            $this->fakeAgentGateways = $gateways;
        }, $this->ai, AiManager::class)($this->gateways);
        Str::createRandomStringsNormally();
        $this->travelBack();
        Cache::flush();
        parent::tearDown();
    }

    // ─── Token estimates and PHP semantics ─────────────────────────────────

    public function test_tokens(): void
    {
        $texts = [
            '', '0', ' ', 'hello world', "it's", 'foo-bar', '-foo', 'a-b-c', 'foo_bar', 'abc123def', '123',
            '你好', '日本語 テスト', 'café', 'café au lait', 'naïve—dash', '…', '!!!', "a'", "''", '--',
            "x'y'z", 'e-mail co-op', 'CamelCase', 'ÄÖÜ', 'α β γ', 'ʼn', 'xʼy', 'x·y', 'ＡＢ', 'a　b',
            'a b', '😀', 'a😀b', 'x’y', 'ab', '«hi»', 'xÿy', 'İstanbul ıi', 'ß ẞ',
            'The quick brown fox jumps over the lazy dog.',
            "Don't stop believin' — hold on to that feelin'!",
            str_repeat('word ', 1000),
            // CJK-heavy: few words for the amount of characters.
            str_repeat('人工智能正在改变世界', 40),
            str_repeat('人工智能正在改变世界', 2).' memory',
            'a '.str_repeat('日本', 6),
            'a '.str_repeat('日本', 7),
            "line one\nline two\r\nline three\ttabbed",
            'https://example.com/path?q=1&other=2',
            '/usr/local/bin:/etc/passwd',
            '0 0 0', '0.0', '-0', '00', ' 0 ', "0\n", 'one 0 two',
            'e.g. i.e. etc.', 'state-of-the-art', 'co-operate', 're-enter', 'x--y', '- - -',
            'ÉCOLE École école', 'Ærø Æ Ø', 'ǆǅ Ǉ', 'ŉ ʼn',
            "a\xC2\xA0".'b', "x\xE2\x80\x89".'y', "a\x0Bb\x0Cc",
            str_repeat(' Déjà vu', 12), str_repeat('word', 1), 'héllo wörld',
        ];

        $this->snapshot('tokens', [
            'format' => 'opencompany.memory.tokens/v1',
            'description' => 'TokenEstimator::estimate with the PHP word count and character count it builds on.',
            'cases' => array_map(fn (string $text): array => [
                'text' => $text,
                'expect' => [
                    'words' => str_word_count($text),
                    'chars' => mb_strlen($text),
                    'tokens' => TokenEstimator::estimate($text),
                ],
            ], $texts),
        ]);
    }

    public function test_php_semantics(): void
    {
        $floats = [
            1.0, 0.5, 2.5, 100.0, 0.1, 0.30000000000000004, 1e-4, 1e-5, 1e15, 1e16, 1e17, 1e20, 1e21, 1e100,
            1.5e300, -2.5e-8, 1.2345678901234568e18, 5e-324, 1.7976931348623157e308, 123456789.123456789,
            1234567.891, 0.00012345, 3.0, -1.5, 9007199254740993.0, 2.5e-10, 7.0e-4, 6.02e23, -1e-7,
            0.3333333333333333, 1.2345678901234567e-5, 9.999999999999999e22, 4.9e-324, 2.2250738585072014e-308,
        ];
        // A deterministic spread of magnitudes and plain decimal fractions:
        // the shortest round-trip form has to agree for every kind of double.
        $state = 7;
        for ($i = 0; $i < 240; $i++) {
            $state = ($state * 1_103_515_245 + 12_345) % 2_147_483_647;
            $floats[] = ($state / 2_147_483_647.0) * pow(2.0, ($state % 640) - 320);
            if ($i % 6 === 0) {
                $floats[] = ($i * 7_919) / 1_000.0;
                $floats[] = ($i + 1) / 7.0;
                $floats[] = $i * 0.1 + 0.05;
                $floats[] = -($i * 13 + 1) * 1_000.0 * pow(10.0, ($i % 40) - 20);
            }
        }
        $rounds = array_merge($floats, [
            -0.0, 12.5, -12.5, 0.49999999999999994, -0.49999999999999994, 12.499999999999998, -12.499999999999998,
            99.99999999999999, -99.99999999999999, 1.4999999999999998, -1.4999999999999998, 0.5, -0.5, 1.5, -1.5,
            2.5, 3.5, -3.5, 4.499999999999999, 9.499999999999998, 999999999999999.9, 3000000000000000.5,
            2000000000000000.25, 1000000000000001.5, 1125899906842624.5, 0.285, 2.675, 1.005, 0.049999999999999996,
            4503599627370496.0, 9007199254740992.0, 0.9999999999999999, 17.499999999999996, 62.5, -62.5,
            83.33333333333333, 16.666666666666664, 33.33333333333333, 66.66666666666666, 50.0, 0.0, 100.0,
        ]);
        $json_values = [
            ['a/b', 'é', "\u{2028}", "\u{2029}", 'quote " backslash \\', "tab\tnew\n", "\x01\x1f", '😀', ''],
            ['key' => 'val/ue', 'nested' => ['0' => 'a', '1' => 'b'], 'other' => ['1' => 'a', '0' => 'b']],
            ['1' => 'a', '0' => 'b', 'x' => 1],
            [],
            [1.0, 0.5, -2.5e-8, 1e17, 1234567.891, 0.30000000000000004, 5e-324],
            [3, -4, true, false, null, 1.5],
            ['path' => '/a/b/c', 'unicode' => 'naïve 日本', 'list' => [1, 2]],
            'plain/string',
            12,
            1.25,
            true,
            null,
        ];
        $keys = [
            ['b', 'a'], ['10', '9', 'path'], ['x', '3', '-1', '0', '1'],
            ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q'],
            ['id'], [], ['path', 'channelId', 'limit', 'offset', 'q', 'filter', 'sort', 'fields', 'include', 'exclude'],
            ['2', '10', '1a'], ['B', 'a'], ['10', 'abc', '9'], ['08', '9'], [' 2', '2 '], ['1.5', '1', '2'], ['-1', '-2', '0'],
            ['00', '0', '-0', '0e2', '0.0', '1'],
        ];

        $this->snapshot('php-semantics', [
            'format' => 'opencompany.memory.php-semantics/v1',
            'description' => 'PHP built-ins whose exact results the memory services depend on.',
            'round' => array_map(fn (float $value): array => ['value' => $value, 'expect' => round($value)], $rounds),
            'levenshtein' => array_map(fn (array $pair): array => [
                'a' => $pair[0], 'b' => $pair[1], 'expect' => levenshtein($pair[0], $pair[1]),
            ], [
                ['kitten', 'sitting'], ['', 'abc'], ['abc', ''], ['abc', 'abc'], ['é', 'e'], ['你好', '好'], ['flaw', 'lawn'],
                ['gumbo', 'gambol'], ['north-1', 'north-l'], ['café', 'cafe'], ['a', ''], ['', ''], ['日本語', '日本'],
            ]),
            'floats' => array_map(fn (float $value): array => ['value' => $value, 'expect' => json_encode($value)], $floats),
            'json' => array_map(fn (mixed $value): array => ['value' => $value, 'expect' => json_encode($value)], $json_values),
            'json_unescaped' => array_map(
                fn (mixed $value): array => ['value' => $value, 'expect' => json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE)],
                $json_values,
            ),
            'key_order' => array_map(fn (array $list): array => [
                'keys' => array_map('strval', $list),
                'expect' => array_map('strval', array_keys(self::sortedKeys($list))),
            ], $keys),
        ]);
    }

    // ─── Chunking ──────────────────────────────────────────────────────────

    public function test_chunking(): void
    {
        $documents = self::documents();
        $cases = [];
        foreach (array_keys($documents) as $name) {
            $cases[] = ['name' => "default: {$name}", 'document' => $name, 'config' => []];
        }
        $variants = [
            'small max' => ['max_chunk_size' => 100],
            'tiny max, small overlap' => ['max_chunk_size' => 40, 'chunk_overlap' => 5],
            'zero overlap' => ['max_chunk_size' => 200, 'chunk_overlap' => 0],
            'negative overlap' => ['max_chunk_size' => 200, 'chunk_overlap' => -30],
            'overlap larger than a chunk' => ['max_chunk_size' => 200, 'chunk_overlap' => 5000],
            'newline separator' => ['separator' => "\n"],
            'triple hash separator' => ['separator' => '### '],
            'space separator' => ['max_chunk_size' => 60, 'separator' => ' '],
            'tab separator' => ['separator' => "\t"],
        ];
        // These variants repeat most of the previous chunk in every chunk, so
        // they only run on short documents to keep the file readable.
        $quirks = [
            'zero overlap' => ['max_chunk_size' => 200, 'chunk_overlap' => 0],
            'negative overlap' => ['max_chunk_size' => 200, 'chunk_overlap' => -30],
            'overlap larger than a chunk' => ['max_chunk_size' => 200, 'chunk_overlap' => 5000],
            'space separator' => ['max_chunk_size' => 60, 'separator' => ' '],
        ];
        unset($variants['zero overlap'], $variants['negative overlap'], $variants['overlap larger than a chunk'], $variants['space separator']);
        foreach (['plain_medium', 'markdown_small', 'code_php', 'cjk_paragraphs', 'tab_table', 'tiny'] as $document) {
            $configs = in_array($document, ['tab_table', 'tiny'], true) ? $variants + $quirks : $variants;
            foreach ($configs as $label => $config) {
                $cases[] = ['name' => "{$label}: {$document}", 'document' => $document, 'config' => $config];
            }
        }

        // Use a document with real splits so a zero or negative overlap
        // exposes PHP's array_slice behaviour at chunk boundaries.
        foreach ([0, -2] as $overlap) {
            $cases[] = [
                'name' => "non-positive overlap across boundaries: {$overlap}",
                'document' => 'three paragraphs',
                'config' => ['max_chunk_size' => 3, 'chunk_overlap' => $overlap],
                'expected_fix' => ['alpha bravo', 'charlie delta', 'echo foxtrot'],
            ];
        }

        $rows = array_map(function (array $case) use ($documents): array {
            $this->configure(['chunking' => $case['config']]);

            $row = [
                'name' => $case['name'],
                'document' => $case['document'],
                'config' => (object) $case['config'],
                'expect' => (new ChunkingService)->chunk($documents[$case['document']]),
            ];
            if (isset($case['expected_fix'])) {
                $row['expected_fix'] = $case['expected_fix'];
            }
            if ($case['document'] === 'three paragraphs') {
                $chunks = $row['expected_fix'] ?? $row['expect'];
                $row['index_metadata'] = array_map(
                    fn (string $content, int $index): array => [
                        'chunk_index' => $index,
                        'content' => $content,
                        'content_hash' => hash('sha256', $content),
                    ],
                    $chunks,
                    array_keys($chunks),
                );
            }

            return $row;
        }, $cases);

        $this->snapshot('chunking', [
            'format' => 'opencompany.memory.chunking/v1',
            'description' => 'ChunkingService::chunk over shared markdown, plain text, code and CJK documents of several sizes.',
            'documents' => (object) $documents,
            'cases' => $rows,
        ]);
    }

    // ─── Context windows ───────────────────────────────────────────────────

    public function test_context_windows(): void
    {
        $cases = [
            ['known provider, known model', 'north-1', 'north', []],
            ['known provider, unknown model uses the provider default', 'north-9', 'north', []],
            ['provider alias is canonicalized', 'north-1', 'NORTH', []],
            ['unknown provider skips the catalog lookup', 'north-1', 'ghost', []],
            ['no provider, exact catalog id', 'south-small', null, []],
            ['no provider, longest prefix wins', 'north-1-mini-preview', null, []],
            ['no provider, prefix', 'north-1x', null, []],
            ['no provider, prefix shared with a longer id', 'north-2-production', null, []],
            ['duplicate id resolves to the first provider', 'north-1', null, []],
            ['no provider, fuzzy within five edits', 'north-l', null, []],
            ['no provider, fuzzy tie keeps the first registry entry', 'beta-z', null, []],
            ['no provider, a case change is five edits', 'NORTH-1', null, []],
            ['no provider, five edits still match', 'south-abcde', null, []],
            ['no provider, six edits use the default', 'southabcdef', null, []],
            ['no provider, unrelated id', 'zzzzzzzzzzzz', null, []],
            ['empty model id', '', null, []],
            ['provider without models', 'anything', 'tiny', []],
            ['exact override wins over the catalog', 'north-1', 'north', ['north-1' => 999999]],
            ['provider-scoped override wins over the catalog', 'north-1', 'south', ['south:north-1' => 55555]],
            ['scoped override of another provider is ignored', 'north-1', 'north', ['south:north-1' => 55555]],
            ['scoped override wins over the plain override', 'north-1', 'north', ['north-1' => 1, 'north:north-1' => 2]],
            ['unknown provider with exact override', 'custom-xl', 'ghost', ['custom-xl' => 500000]],
            ['override replaces the catalog window in prefix matches', 'south-small-v2', null, ['south-small' => 7000]],
            ['override-only prefix', 'custom-xl-2026', null, ['custom-xl' => 500000]],
            ['override-only fuzzy', 'custom-x1', null, ['custom-xl' => 500000]],
            ['scoped override is not used without a provider', 'north-1', null, ['north:north-1' => 2]],
            ['known provider never prefix-matches inside the catalog', 'south-small-v2', 'south', []],
            ['alias provider with prefix-only model', 'north-1-preview', 'north-ai', []],
            ['small default window', 'unrelated-model', null, [], ['default' => 8192]],
            ['default applies when nothing matches', 'totally-unknown', 'unknown-provider', [], ['default' => 12345]],
        ];

        $rows = [];
        foreach ($cases as $case) {
            [$name, $model, $provider, $overrides] = $case;
            $contextConfig = $case[4] ?? [];
            $this->configure(['context_windows' => $contextConfig]);
            $this->setSetting('model_context_windows', $overrides);
            $registry = new ModelContextRegistry(self::catalog(self::CATALOG));
            $rows[] = [
                'name' => $name,
                'model' => $model,
                'provider' => $provider,
                'overrides' => (object) $overrides,
                'config' => (object) $contextConfig,
                'expect' => $registry->getContextWindow($model, $provider),
            ];
        }

        $this->snapshot('context-windows', [
            'format' => 'opencompany.memory.context-windows/v1',
            'description' => 'ModelContextRegistry::getContextWindow lookup order over a synthetic AI catalog.',
            'catalog' => ['providers' => self::CATALOG],
            'cases' => $rows,
        ]);
    }

    // ─── Context budget ────────────────────────────────────────────────────

    public function test_budget(): void
    {
        $long_prompt = str_repeat('system instruction ', 600);
        $cases = [
            ['empty conversation', 'north', 'north-1', 0, null, [], []],
            ['small conversation', 'north', 'north-1', 1000, null, [], []],
            ['short system prompt', 'north', 'north-1', 1000, 'Be helpful.', [], []],
            ['zero-token system prompt', 'north', 'north-1', 1000, '0', [], []],
            ['long system prompt', 'north', 'north-1', 1000, $long_prompt, [], []],
            ['CJK-heavy system prompt', 'north', 'north-1', 1000, str_repeat('系统指令', 80), [], []],
            ['below the flush threshold', 'north', 'north-1', 7000, null, [], []],
            ['just above the flush threshold', 'north', 'north-1', 7900, null, [], []],
            ['just below the compaction threshold', 'north', 'north-1', 11180, null, [], []],
            ['just above the compaction threshold', 'north', 'north-1', 11190, null, [], []],
            ['above the blocking threshold', 'north', 'north-1', 14100, null, [], []],
            ['beyond the window', 'north', 'north-1', 90000, null, [], []],
            ['large window model', 'north', 'north-2-pro', 150000, null, [], []],
            ['small provider default', 'tiny', 'unknown-model', 500, null, [], []],
            ['window smaller than the reserves', 'tiny', 'beta-x', 500, null, [], []],
            ['override below the reserves', 'north', 'north-1', 500, null, [], ['north-1' => 5000]],
            ['override above the catalog', 'north', 'north-1', 5000, null, [], ['north-1' => 60000]],
            ['custom ratios', 'north', 'north-1', 8000, null, ['budget' => ['warning_ratio' => 0.5, 'blocking_margin_tokens' => 500]], []],
            ['custom margin and reserve', 'north', 'north-1', 8000, null, ['compaction' => ['safety_margin' => 1.5, 'output_reserve' => 1000, 'threshold_ratio' => 0.6]], []],
            ['custom fallback reserve', 'north', 'north-1', 8000, null, ['compaction' => ['system_prompt_fallback_reserve' => 100]], []],
            ['custom soft threshold', 'north', 'north-1', 8000, null, ['memory_flush' => ['soft_threshold_tokens' => 100]], []],
            ['large soft threshold', 'north', 'north-1', 8000, null, ['memory_flush' => ['soft_threshold_tokens' => 100000]], []],
            ['default window model', 'ghost', 'no-such-model', 8000, null, [], []],
        ];

        $rows = [];
        foreach ($cases as [$name, $provider, $model, $tokens, $systemPrompt, $overrides, $windows]) {
            $this->configure($overrides);
            $this->setSetting('model_context_windows', $windows);
            $budget = new ContextBudget(new ModelContextRegistry(self::catalog(self::CATALOG)), app(DynamicProviderResolver::class));
            $rows[] = [
                'name' => $name,
                'provider' => $provider,
                'model' => $model,
                'overrides' => (object) $windows,
                'message_tokens' => $tokens,
                'system_prompt' => $systemPrompt,
                'config' => (object) $overrides,
                'expect' => $budget->snapshot($provider, $model, $tokens, $systemPrompt),
            ];
        }

        $this->snapshot('budget', [
            'format' => 'opencompany.memory.budget/v1',
            'description' => 'ContextBudget::snapshot thresholds for synthetic conversations.',
            'catalog' => ['providers' => self::CATALOG],
            'cases' => $rows,
        ]);
    }

    // ─── Retry pruning and deduplication ───────────────────────────────────

    public function test_pruning(): void
    {
        $big = str_repeat('a ', 520);
        $huge = str_repeat('b ', 3000);
        $batch = array_fill(0, 50, str_repeat('c ', 20));
        // Each case: transcript, then pruning overrides.
        $cases = [
            'four large reads keep the last two' => [[
                self::read('c1', $big), self::read('c2', $big), self::talk('what is next?'), self::read('c3', $big), self::read('c4', $big),
            ], []],
            'write results are never pruned' => [[
                self::toolResult('c1', 'write_file', ['path' => '/a'], $big), self::toolResult('c2', 'write_file', ['path' => '/b'], $big), self::toolResult('c3', 'write_file', ['path' => '/c'], $big),
            ], []],
            'unknown tools are never pruned' => [[
                self::toolResult('c1', 'mcp_tool', [], $big), self::toolResult('c2', 'mcp_tool', [], $big), self::toolResult('c3', 'mcp_tool', [], $big),
            ], []],
            'small results are not worth a placeholder' => [[
                self::read('c1', 'tiny'), self::read('c2', 'tiny'), self::read('c3', 'tiny'),
            ], ['min_result_tokens' => 400]],
            'empty results are skipped' => [[
                self::read('c1', '   '), self::read('c2', ''), self::read('c3', $big), self::read('c4', $big),
            ], []],
            'non-string, non-array results are skipped' => [[
                self::toolResult('c1', 'read_file', ['path' => 1], 42), self::toolResult('c2', 'read_file', ['path' => 2], true), self::toolResult('c3', 'read_file', ['path' => 3], null),
            ], ['min_result_tokens' => 0]],
            'empty arrays are skipped' => [[
                self::toolResult('c1', 'read_file', ['path' => 1], []), self::toolResult('c2', 'read_file', ['path' => 2], []),
            ], ['min_result_tokens' => 0]],
            'large array results are pruned' => [[
                self::toolResult('c1', 'list_files', ['dir' => '/'], $batch), self::toolResult('c2', 'list_files', ['dir' => '/x'], $batch), self::toolResult('c3', 'list_files', ['dir' => '/y'], $batch),
            ], []],
            'a message is pruned only when every result qualifies' => [[
                self::results([self::tool('r1', 'read_file', ['path' => '/a'], $big), self::tool('r2', 'read_file', ['path' => '/b'], 'small')]),
                self::read('c2', $big), self::read('c3', $big),
            ], []],
            'multi-result messages count every pruned result' => [[
                self::results([self::tool('r1', 'read_file', ['path' => '/a'], $big), self::tool('r2', 'read_file', ['path' => '/b'], $big)]),
                self::results([self::tool('r3', 'read_file', ['path' => '/c'], $big), self::tool('r4', 'read_file', ['path' => '/d'], $big)]),
                self::results([self::tool('r5', 'read_file', ['path' => '/e'], $big), self::tool('r6', 'read_file', ['path' => '/f'], $big)]),
            ], []],
            'exactly the kept number of candidates' => [[
                self::read('c1', $big), self::read('c2', $big),
            ], []],
            'savings below the minimum total' => [[
                self::read('c1', str_repeat('w ', 330)), self::read('c2', $big), self::read('c3', $big),
            ], []],
            'lower minimum total prunes the same transcript' => [[
                self::read('c1', str_repeat('w ', 330)), self::read('c2', $big), self::read('c3', $big),
            ], ['min_total_saved_tokens' => 300]],
            'pruning disabled' => [[
                self::read('c1', $big), self::read('c2', $big), self::read('c3', $big),
            ], ['enabled' => false]],
            'keep no recent results' => [[
                self::read('c1', $big), self::read('c2', $big),
            ], ['keep_recent_read_results' => 0]],
            'negative keep count prunes everything' => [[
                self::read('c1', $big), self::read('c2', $big), self::read('c3', $big),
            ], ['keep_recent_read_results' => -2]],
            'tiny thresholds' => [[
                self::read('c1', str_repeat('w ', 40)), self::read('c2', str_repeat('w ', 50)), self::talk('thanks'), self::read('c3', str_repeat('w ', 60)),
            ], ['min_result_tokens' => 1, 'min_total_saved_tokens' => 1]],
            'a result cheaper than its placeholder saves nothing' => [[
                self::read('c1', 'hi'), self::read('c2', 'hey'), self::read('c3', 'yo'),
            ], ['min_result_tokens' => 0, 'min_total_saved_tokens' => 0]],
            'huge results with default limits' => [[
                self::read('c1', $huge), self::talk('summarize'), self::read('c2', $huge), self::read('c3', $huge), self::read('c4', $huge), self::read('c5', $huge),
            ], []],
            'unicode and slashes in array results' => [[
                self::toolResult('c1', 'search', ['q' => '日本'], ['path' => '/a/b', 'name' => 'café', 'items' => ['x' => 'y']]),
                self::toolResult('c2', 'search', ['q' => '日本'], ['path' => '/a/b', 'name' => 'café', 'items' => array_fill(0, 450, 'v')]),
                self::toolResult('c3', 'search', ['q' => '日本'], ['path' => '/a/b', 'name' => 'café', 'items' => array_fill(0, 450, 'v')]),
                self::toolResult('c4', 'search', ['q' => '日本'], ['path' => '/a/b', 'name' => 'café', 'items' => array_fill(0, 450, 'v')]),
                self::toolResult('c5', 'search', ['q' => '日本'], ['path' => '/a/b', 'name' => 'café', 'items' => array_fill(0, 450, 'v')]),
            ], []],
            'CJK-heavy results' => [[
                self::read('c1', str_repeat('早期', 500)), self::read('c2', str_repeat('早期', 500)), self::read('c3', str_repeat('早期', 500)),
            ], []],
            'result ids survive' => [[
                self::toolResult('c1', 'read_file', ['path' => '/a'], $big, 'res-1'), self::toolResult('c2', 'read_file', ['path' => '/b'], $big, 'res-2'),
                self::toolResult('c3', 'read_file', ['path' => '/c'], $big, 'res-3'), self::toolResult('c4', 'read_file', ['path' => '/d'], $big, 'res-4'),
            ], []],
            'empty transcript' => [[], []],
            'only chat messages' => [[self::talk('one'), self::talk('two')], []],
            'non-read types mixed in keep one recent read' => [[
                self::read('c1', $big), self::toolResult('c2', 'unknown', [], $big), self::read('c3', $big), self::toolResult('c4', 'write_file', ['path' => '/x'], $big), self::read('c5', $big),
            ], ['keep_recent_read_results' => 1]],
        ];

        $rows = array_map(function (string $name, array $case): array {
            [$messages, $pruning] = $case;
            $this->configure(['pruning' => $pruning]);
            $result = (new ContextPruner(self::toolRegistry(self::TOOL_TYPES)))->prune(self::toolMessages($messages));

            return [
                'name' => $name,
                'config' => (object) ['pruning' => $pruning],
                'tool_types' => (object) self::TOOL_TYPES,
                'messages' => $messages,
                'expect' => [
                    'messages' => self::serializeMessages($result['messages']),
                    'pruned_results' => $result['pruned_results'],
                    'estimated_tokens_saved' => $result['estimated_tokens_saved'],
                ],
            ];
        }, array_keys($cases), array_values($cases));

        $this->snapshot('pruning', [
            'format' => 'opencompany.memory.pruning/v1',
            'description' => 'ContextPruner::prune over synthetic retry transcripts with tool results.',
            'cases' => $rows,
        ]);
    }

    public function test_deduplication(): void
    {
        // Each case is the list of messages of one transcript.
        $cases = [
            'identical reads keep the latest' => [self::read('c1', 'hello world'), self::read('c2', 'hello world')],
            'different arguments are different calls' => [
                self::toolResult('c1', 'read_file', ['path' => '/a'], 'same'), self::toolResult('c2', 'read_file', ['path' => '/b'], 'same'),
            ],
            'argument key order does not matter' => [
                self::toolResult('c1', 'search', ['query' => 'x', 'limit' => 5], 'rows'), self::toolResult('c2', 'search', ['limit' => 5, 'query' => 'x'], 'rows'),
            ],
            'numeric argument keys sort numerically' => [
                self::toolResult('c1', 'grid', ['10' => 'j', '9' => 'i', '2' => 'b'], 'ok'), self::toolResult('c2', 'grid', ['2' => 'b', '9' => 'i', '10' => 'j'], 'ok'),
            ],
            'numeric-looking argument keys compare numerically' => [
                self::toolResult('c1', 'grid', ['08' => 'j', '9' => 'i'], 'ok'), self::toolResult('c2', 'grid', ['9' => 'i', '08' => 'j'], 'ok'),
                self::toolResult('c3', 'grid', ['08' => 'j', '9' => 'i'], 'other'),
            ],
            'different results are kept' => [
                self::toolResult('c1', 'read_file', ['path' => '/a'], 'first'), self::toolResult('c2', 'read_file', ['path' => '/a'], 'second'),
            ],
            'write results are never superseded' => [
                self::toolResult('c1', 'send_message', ['channelId' => 'c', 'message' => 'hi'], 'Message sent successfully.'),
                self::toolResult('c2', 'send_message', ['channelId' => 'c', 'message' => 'hi'], 'Message sent successfully.'),
            ],
            'unknown tools are never superseded' => [self::toolResult('c1', 'mcp_tool', ['a' => 1], 'x'), self::toolResult('c2', 'mcp_tool', ['a' => 1], 'x')],
            'three identical reads keep only the last' => [self::read('c1', 'dup'), self::talk('hm'), self::read('c2', 'dup'), self::read('c3', 'dup')],
            'duplicates inside one message' => [self::talk('first'), self::results([self::tool('r1', 'read_file', ['path' => '/a'], 'x'), self::tool('r2', 'read_file', ['path' => '/a'], 'x')])],
            'array results compare by their encoded form' => [
                self::toolResult('c1', 'read_file', ['path' => '/a'], ['a' => 1, 'b' => [1, 2]]), self::toolResult('c2', 'read_file', ['path' => '/a'], ['a' => 1, 'b' => [1, 2]]),
            ],
            'array results with another key order are different' => [
                self::toolResult('c1', 'read_file', ['path' => '/a'], ['a' => 1, 'b' => 2]), self::toolResult('c2', 'read_file', ['path' => '/a'], ['b' => 2, 'a' => 1]),
            ],
            'already superseded results are left alone' => [
                self::read('c1', '[Superseded - identical result returned by later call]'), self::read('c2', 'fresh'), self::read('c3', 'fresh'),
            ],
            'a different tool name is a different signature' => [self::toolResult('c1', 'read_file', ['path' => '/a'], 'x'), self::toolResult('c2', 'other_read', ['path' => '/a'], 'x')],
            'the result id is not part of the signature' => [
                self::toolResult('c1', 'read_file', ['path' => '/a'], 'x', 'res-1'), self::toolResult('c2', 'read_file', ['path' => '/a'], 'x', 'res-2'),
            ],
            'unicode and slashes in arguments' => [
                self::toolResult('c1', 'search', ['q' => '日本/cé'], 'x'), self::toolResult('c2', 'search', ['q' => '日本/cé'], 'x'), self::toolResult('c3', 'search', ['q' => '日本/ce'], 'x'),
            ],
            'empty arguments' => [self::toolResult('c1', 'list_files', [], 'x'), self::toolResult('c2', 'list_files', [], 'x')],
            'float and string results' => [
                self::toolResult('c1', 'count', [], 1.5), self::toolResult('c2', 'count', [], 1.5), self::toolResult('c3', 'count', [], '1.5'),
            ],
            'boolean results' => [self::toolResult('c1', 'exists', [], true), self::toolResult('c2', 'exists', [], true), self::toolResult('c3', 'exists', [], false)],
            'nested argument objects keep their order' => [
                self::toolResult('c1', 'filter', ['options' => ['b' => 1, 'a' => 2]], 'x'), self::toolResult('c2', 'filter', ['options' => ['b' => 1, 'a' => 2]], 'x'),
                self::toolResult('c3', 'filter', ['options' => ['a' => 2, 'b' => 1]], 'x'),
            ],
            'nested numeric keys' => [
                self::toolResult('c1', 'filter', ['options' => ['1' => 'b', '0' => 'a']], 'x'), self::toolResult('c2', 'filter', ['options' => ['0' => 'a', '1' => 'b']], 'x'),
            ],
            'single message is returned untouched' => [self::results([self::tool('r1', 'read_file', ['path' => '/a'], 'x'), self::tool('r2', 'read_file', ['path' => '/a'], 'x')])],
            'empty transcript' => [],
            'empty string results' => [self::read('c1', ''), self::read('c2', '')],
            'longer conversation with repeats' => [
                self::read('c1', 'a'), self::read('c2', 'b'), self::read('c3', 'c'), self::talk('go on'), self::read('c4', 'a'), self::read('c5', 'd'),
                self::results([self::tool('r6', 'read_file', ['path' => '/tmp/example.txt'], 'b'), self::tool('r7', 'read_file', ['path' => '/x'], 'e')]),
                self::read('c8', 'e'), self::read('c9', 'a'),
            ],
        ];
        $rows = array_map(function (string $name, array $messages): array {
            $result = (new ToolResultDeduplicator(self::toolRegistry(self::TOOL_TYPES)))->deduplicate(self::toolMessages($messages));

            return [
                'name' => $name,
                'tool_types' => (object) self::TOOL_TYPES,
                'messages' => $messages,
                'expect' => ['messages' => self::serializeMessages($result['messages']), 'deduplicated' => $result['deduplicated']],
            ];
        }, array_keys($cases), array_values($cases));

        $this->snapshot('deduplication', [
            'format' => 'opencompany.memory.deduplication/v1',
            'description' => 'ToolResultDeduplicator::deduplicate over synthetic transcripts.',
            'cases' => $rows,
        ]);
    }

    public function test_truncation(): void
    {
        $lines = fn (int $count): string => implode("\n", array_map(fn (int $i): string => "line-{$i}".str_repeat('x', $i % 7), range(1, $count)));
        // Each case: tool call id, result, then tool_results overrides.
        $cases = [
            'small output is returned as is' => ['call-1', 'just a short result', []],
            'array result is returned as is' => ['call-1', ['rows' => [1, 2, 3]], []],
            'integer result' => ['call-1', 42, []],
            'null result' => ['call-1', null, []],
            'empty string' => ['call-1', '', []],
            'too many lines' => ['call-123', "line-1\nline-2\nline-3\nline-4\nline-5", ['max_lines' => 3]],
            'exactly the line limit' => ['call-123', "line-1\nline-2\nline-3", ['max_lines' => 3]],
            'line limit with a trailing newline' => ['call-123', "line-1\nline-2\nline-3\n", ['max_lines' => 3]],
            'zero line limit' => ['call-123', "line-1\nline-2", ['max_lines' => 0]],
            'too many bytes' => ['call-123', str_repeat('a', 100), ['max_bytes' => 40]],
            'exactly the byte limit' => ['call-123', str_repeat('a', 40), ['max_bytes' => 40]],
            'bytes cut on a multibyte boundary' => ['call-123', str_repeat('é', 30), ['max_bytes' => 40]],
            'bytes cut inside an emoji' => ['call-123', str_repeat('😀', 30), ['max_bytes' => 40]],
            'bytes cut inside CJK' => ['call-123', str_repeat('日本語', 20), ['max_bytes' => 10]],
            'lines then bytes' => ['call-123', implode("\n", array_fill(0, 10, str_repeat('b', 30))), ['max_lines' => 4, 'max_bytes' => 70]],
            'windows line endings' => ['call-123', implode("\r\n", array_fill(0, 6, 'row')), ['max_lines' => 4]],
            'default limits' => ['call-123', $lines(2500), []],
            'default limits with long lines' => ['call-9', str_repeat('z', 30000)."\n".str_repeat('y', 21000), []],
            'unsafe tool call id' => ['../evil/../../etc/passwd id', "a\nb\nc\nd", ['max_lines' => 2]],
            'unicode tool call id' => ['call/café-1', "a\nb\nc\nd", ['max_lines' => 2]],
            'id without safe characters' => ['///', "a\nb\nc\nd", ['max_lines' => 2]],
            'empty tool call id' => ['', "a\nb\nc\nd", ['max_lines' => 2]],
            'custom path prefix' => ['call-123', "a\nb\nc\nd", ['max_lines' => 2, 'path' => '/custom/prefix/']],
            'blank lines count' => ['call-123', "a\n\n\nb\n\n", ['max_lines' => 3]],
            'one byte limit' => ['call-123', 'héllo', ['max_bytes' => 1]],
        ];

        $rows = [];
        foreach ($cases as $name => [$toolCallId, $result, $toolResults]) {
            Storage::fake('local');
            $this->configure(['tool_results' => $toolResults]);
            // Resolved without arguments, as the application does, so the
            // constructor applies the configured path and limits itself.
            $truncator = new OutputTruncator;
            $truncated = $truncator->truncate($result, $toolCallId);
            $stored = [];
            foreach (Storage::disk('local')->allFiles() as $file) {
                $content = Storage::disk('local')->get($file);
                $stored[] = ['path' => $file, 'bytes' => strlen($content), 'sha256' => hash('sha256', $content)];
            }
            $rows[] = [
                'name' => $name,
                'tool_call_id' => $toolCallId,
                'result' => $result,
                'now' => self::NOW,
                'config' => (object) $toolResults,
                'expect' => ['result' => $truncated, 'stored' => $stored],
            ];
        }
        Storage::fake('local');

        $this->snapshot('truncation', [
            'format' => 'opencompany.memory.truncation/v1',
            'description' => 'OutputTruncator::truncate previews and the full outputs it stores.',
            'cases' => $rows,
        ]);
    }

    // ─── Compaction and flush ──────────────────────────────────────────────

    public function test_compaction(): void
    {
        $small = fn (int $count): string => implode(' ', array_fill(0, $count, 'token'));
        $specs = fn (array $rows): array => array_map(fn (array $row): array => [
            'id' => $row[0], 'content' => $row[1], 'author_id' => $row[2] ?? 'human-1', 'author_name' => array_key_exists(3, $row) ? $row[3] : 'Ada',
        ], $rows);

        // Split plans: transcript, compaction overrides, agent id.
        $plan_cases = [
            'too few messages to keep' => [[['m1', $small(50)], ['m2', $small(10)], ['m3', $small(10)]], [], 'agent-1'],
            'short conversation stays verbatim' => [[['m1', 'a'], ['m2', 'b'], ['m3', 'c'], ['m4', 'd'], ['m5', 'e']], ['keep_recent_tokens' => 50], 'agent-1'],
            'splits before a large old message' => [[['m1', $small(200)], ['m2', $small(10)], ['m3', $small(10)], ['m4', $small(10)], ['m5', $small(10)]], ['keep_recent_tokens' => 50], 'agent-1'],
            'splits in the middle' => [
                array_map(fn (int $i): array => ["m{$i}", $small(20)], range(1, 7)), ['keep_recent_tokens' => 60, 'min_keep_messages' => 2], 'agent-1',
            ],
            'exactly at the keep limit is still kept' => [
                array_map(fn (int $i): array => ["m{$i}", $small(20)], range(1, 4)), ['keep_recent_tokens' => 65, 'min_keep_messages' => 2], 'agent-1',
            ],
            'one token over the limit splits' => [
                array_map(fn (int $i): array => ["m{$i}", $small(20)], range(1, 4)), ['keep_recent_tokens' => 64, 'min_keep_messages' => 2], 'agent-1',
            ],
            'the newest message alone above the limit' => [
                [['m1', $small(5)], ['m2', $small(5)], ['m3', $small(5)], ['m4', $small(500)]], ['keep_recent_tokens' => 100, 'min_keep_messages' => 1], 'agent-1',
            ],
            'empty and zero contents' => [
                [['m1', ''], ['m2', '0'], ['m3', $small(30)], ['m4', $small(30)], ['m5', ''], ['m6', $small(30)]], ['keep_recent_tokens' => 40, 'min_keep_messages' => 2], 'agent-1',
            ],
            'default limits with large messages' => [
                array_map(fn (int $i): array => ["m{$i}", implode(' ', array_fill(0, 2000, 't')), $i % 2 ? 'human-1' : 'agent-1'], range(1, 10)), [], 'agent-1',
            ],
            'zero minimum keep' => [[['m1', $small(20)], ['m2', $small(20)], ['m3', $small(20)]], ['keep_recent_tokens' => 30, 'min_keep_messages' => 0], 'agent-1'],
            'minimum keep above the conversation length' => [
                [['m1', $small(100)], ['m2', $small(10)], ['m3', $small(10)]], ['keep_recent_tokens' => 50, 'min_keep_messages' => 10], 'agent-1',
            ],
            'CJK-heavy content' => [
                [['m1', str_repeat('记忆', 200)], ['m2', str_repeat('记忆', 200)], ['m3', '短文'], ['m4', '短文']], ['keep_recent_tokens' => 200, 'min_keep_messages' => 2], 'agent-1',
            ],
            'single message' => [[['m1', $small(500)]], ['keep_recent_tokens' => 10, 'min_keep_messages' => 0], 'agent-1'],
            'empty transcript' => [[], ['keep_recent_tokens' => 10], 'agent-1'],
        ];
        $service = $this->compactionService($this->fakeBudget(null, false));
        $plans = [];
        foreach ($plan_cases as $name => [$rows, $compaction, $agentId]) {
            $this->configure(['compaction' => $compaction]);
            $plan = self::callPrivate($service, 'buildPlan', new Collection(array_map(fn (array $row): object => (object) $row, $specs($rows))));
            $plans[] = [
                'name' => $name,
                'agent_id' => $agentId,
                'config' => (object) ['compaction' => $compaction],
                'messages' => $specs($rows),
                'expect' => ['plan' => $plan === null ? null : [
                    'split_index' => $plan->splitIndex,
                    'tokens_to_summarize' => $plan->tokensToSummarize,
                    'tokens_to_keep' => $plan->tokensToKeep,
                    'last_summarized_message_id' => $plan->lastSummarizedMessageId(),
                    'summarize' => $plan->messagesToSummarize->pluck('id')->all(),
                    'keep' => $plan->messagesToKeep->pluck('id')->all(),
                ]],
            ];
        }

        $durable = "## Objectives\n- none\n## Decisions\n- Ship on Friday\n- Use Postgres\n## Open Work\n- none\n## Durable Facts\n- Ada prefers dark mode\n## References\n- none";
        $nothing = "## Objectives\n- none\n## Decisions\n- none\n## Durable Facts\n- none\n## References\n- none";
        $later = fn (int $from, int $to): array => array_map(fn (int $i): array => [
            "m{$i}", "message {$i} ".str_repeat('word ', 40), $i % 2 ? 'human-1' : 'agent-1', $i % 2 ? 'Ada' : 'Riv',
        ], range($from, $to));
        $existing = fn (array $overrides = []): array => array_merge([
            'summary' => 'earlier summary', 'tokens_before' => 900, 'tokens_after' => 120, 'compaction_count' => 1,
            'flush_count' => 0, 'messages_summarized' => 12, 'last_message_id' => 'm4', 'failure_count' => 0, 'circuit_minutes' => null,
        ], $overrides);
        // Full compact() runs: transcript, existing summary row, faked model behaviour, compaction overrides.
        $run_cases = [
            'first compaction' => [$later(1, 8), null, 'summary', ['keep_recent_tokens' => 250]],
            'second compaction loads only newer messages' => [$later(1, 10), $existing(), 'summary', ['keep_recent_tokens' => 250]],
            'too few new messages' => [$later(1, 10), $existing(['last_message_id' => 'm7']), 'summary', ['keep_recent_tokens' => 250]],
            'existing summary is quoted as previous summary' => [$later(1, 8), $existing(['last_message_id' => null]), 'summary', ['keep_recent_tokens' => 250]],
            'previous summary of zero is omitted' => [$later(1, 8), $existing(['last_message_id' => null, 'summary' => '0']), 'summary', ['keep_recent_tokens' => 250]],
            'empty previous summary' => [$later(1, 8), $existing(['last_message_id' => null, 'summary' => '']), 'summary', ['keep_recent_tokens' => 250]],
            'flush count resets after compaction' => [$later(1, 8), $existing(['flush_count' => 3]), 'summary', ['keep_recent_tokens' => 250]],
            'open circuit skips compaction' => [$later(1, 8), $existing(['circuit_minutes' => 10]), 'summary', ['keep_recent_tokens' => 250]],
            'expired circuit allows compaction' => [$later(1, 8), $existing(['circuit_minutes' => -10]), 'summary', ['keep_recent_tokens' => 250]],
            'successful compaction clears the failure state' => [$later(1, 8), $existing(['failure_count' => 2]), 'summary', ['keep_recent_tokens' => 250]],
            'last message id of a missing message loads everything' => [$later(1, 8), $existing(['last_message_id' => 'gone']), 'summary', ['keep_recent_tokens' => 250]],
            'nothing new to summarize' => [$later(1, 8), $existing(['last_message_id' => 'm4']), 'summary', []],
            'durable memories go to the log' => [$later(1, 8), null, $durable, ['keep_recent_tokens' => 250]],
            'nothing durable still writes the bullets' => [$later(1, 8), null, $nothing, ['keep_recent_tokens' => 250]],
            'extraction disabled' => [$later(1, 8), null, $durable, ['keep_recent_tokens' => 250, 'memory_extraction' => ['enabled' => false]]],
            'extraction cap' => [$later(1, 8), null, $durable, ['keep_recent_tokens' => 250, 'memory_extraction' => ['max_items' => 2]]],
            'first failure records the error' => [$later(1, 8), null, 'throws', ['keep_recent_tokens' => 250]],
            'third failure trips the circuit' => [$later(1, 8), $existing(['failure_count' => 2]), 'throws', ['keep_recent_tokens' => 250]],
            'failure keeps the previous summary' => [$later(1, 8), $existing(['flush_count' => 2, 'compaction_count' => 4]), 'throws', ['keep_recent_tokens' => 250]],
            'custom circuit breaker trips on the first failure' => [$later(1, 8), null, 'throws', ['keep_recent_tokens' => 250, 'circuit_breaker' => ['after_failures' => 1, 'cooldown_minutes' => 5]]],
            'long cooldown' => [$later(1, 8), $existing(['failure_count' => 1]), 'throws', ['keep_recent_tokens' => 250, 'circuit_breaker' => ['after_failures' => 2, 'cooldown_minutes' => 90]]],
            'failure with nothing to summarize' => [$later(1, 8), $existing(['last_message_id' => 'm4']), 'throws', []],
            'empty and zero contents are left out of the transcript' => [[['m1', str_repeat('a ', 80), 'human-1', 'Ada'], ['m2', '', 'human-1', 'Ada'], ['m3', '0', 'human-1', 'Ada'], ['m4', str_repeat('d ', 40), 'human-2', 'Grace'], ['m5', str_repeat('e ', 40), 'agent-1', 'Riv']], null, $durable, ['keep_recent_tokens' => 110, 'min_keep_messages' => 2]],
            'agent turns are assistant messages' => [[['m1', 'Please summarize', 'human-1', 'Ada'], ['m2', 'Sure', 'agent-1', 'Riv'], ['m3', 'Thanks a lot', 'human-2', 'Grace'], ['m4', str_repeat('d ', 40), 'human-2', 'Grace'], ['m5', str_repeat('e ', 40), 'agent-1', 'Riv']], null, $durable, ['keep_recent_tokens' => 110, 'min_keep_messages' => 2]],
            'summary of another agent is ignored' => [$later(1, 8), $existing(['agent_id' => 'agent-1']), 'summary', ['keep_recent_tokens' => 250]],
        ];
        $runs = [];
        foreach ($run_cases as $name => [$messages, $existingRow, $response, $compaction]) {
            $runs[] = $this->recordCompactionRun($name, $specs($messages), $existingRow, $response, $compaction, $name === 'summary of another agent is ignored' ? 'agent-2' : 'agent-1');
        }

        $summaries = [
            'clean summary' => "## Objectives\n- Launch the portal\n\n## Decisions\n- Use Postgres for search\n- Ship on Friday\n\n## Open Work\n- none\n\n## Durable Facts\n- Ada prefers dark mode\n- Standup is at 09:30 CET\n\n## References\n- docs/planning/memory-implementation.md",
            'missing sections' => "## Objectives\n- Something\n## Open Work\n- nothing",
            'decisions only' => "## Decisions\n- Choice A",
            'durable facts only' => "## Durable Facts\n- Fact",
            'case-insensitive headings' => "## dEcIsIoNs\n- mixed case\n\n## DURABLE FACTS\n- shouting",
            'headings with extra whitespace' => "##  Decisions  \n- spaced\n\n##\tDurable Facts\t\n- tabbed",
            'heading followed by a newline' => "##\nDecisions\n- next line heading\n## Durable Facts\n- x",
            'windows line endings' => "## Decisions\r\n- crlf\r\n\r\n## Durable Facts\r\n- crlf fact",
            'bullets need the dash at the line start' => "## Decisions\n  - indented dash\n- real bullet\n\t- tabbed\n- another",
            'bullet text with extra spaces' => "## Decisions\n-   padded bullet   \n- a   b\n-  c",
            'bullet continuation lines' => "## Decisions\n- first line\n  continuation line\n- second",
            'bullet with only whitespace before a line break' => "## Decisions\n- \nnext line captured\n- normal",
            'duplicate bullets keep their first position' => "## Durable Facts\n- Same fact\n## Decisions\n- Same fact\n- Other\n## Durable Facts\n- Third",
            'zero bullet is dropped' => "## Decisions\n- 0\n- one",
            'subheadings do not end a section' => "## Decisions\n- first\n### Sub heading\n- still decisions\n#### deeper\n- more\n## Durable Facts\n- fact",
            'heading at the end without bullets' => "## Objectives\n- x\n## Decisions\n",
            'level three headings are not sections' => "### Decisions\n- not a section\n## Durable Facts\n- yes",
            'blank lines between sections' => "## Decisions\n\n\n- after blanks\n\n\n\n## Durable Facts\n\n- fact",
            'heading inside a bullet' => "## Decisions\n- see ## Durable Facts\n- second\n## Durable Facts\n- fact",
            'heading with trailing punctuation' => "## Decisions (final)\n- not this heading\n## Durable Facts!\n- nope either\n## Durable Facts\n- yes",
            'dashes only' => "## Decisions\n-\n- \n--\n- -x\n## Durable Facts\n-\n- y",
            'unicode bullets' => "## Decisions\n– en dash\n- hyphen 日本\n## Durable Facts\n– x\n- café ñ",
            'no headings at all' => 'Just prose about decisions and durable facts.',
            'empty summary' => '',
            'long bullets' => "## Decisions\n- ".str_repeat('long ', 40)."\n- short\n## Durable Facts\n- ".str_repeat('fact ', 30),
            'tabs and non-breaking spaces in bullets' => "## Decisions\n-\ttab bullet\n- a\xC2\xA0b\n- c\x0Bd\x0Ce",
            'heading indented by a space is not a heading' => " ## Decisions\n- no\n## Durable Facts\n- yes",
            'same heading twice' => "## Decisions\n- first\n## Durable Facts\n- fact\n## Decisions\n- ignored",
            'heading like text inside a section' => "## Decisions\n- see the\n##Remote heading\n- more\n## Durable Facts\n- fact",
            'bullets after a heading without a blank line' => "## Decisions\n- a\n- b\n## Durable Facts\n- c",
        ];
        $extract = [];
        foreach ($summaries as $name => $summary) {
            $extract[] = ['name' => $name, 'summary' => $summary, 'expect' => (new CompactionMemoryExtractor)->extract($summary)];
        }

        // Decisions: compaction overrides or flush overrides, circuit state, budget input.
        $compaction_decisions = [
            'above the compaction threshold' => [null, [], null, ['north-1', 'north', 14000, null]],
            'below the threshold' => [null, [], null, ['north-1', 'north', 5000, null]],
            'compaction disabled by setting' => [false, [], null, ['north-1', 'north', 14000, null]],
            'compaction disabled by config' => [null, ['enabled' => false], null, ['north-1', 'north', 14000, null]],
            'compaction re-enabled by setting' => [true, ['enabled' => false], null, ['north-1', 'north', 14000, null]],
            'open circuit blocks compaction' => [null, [], 10, ['north-1', 'north', 14000, null]],
            'expired circuit allows compaction' => [null, [], -10, ['north-1', 'north', 14000, null]],
            'circuit open exactly now' => [null, [], 0, ['north-1', 'north', 14000, null]],
            'budget failure is treated as no compaction' => [null, [], null, 'throws'],
            'disabled setting wins over an open circuit' => [false, [], 10, ['north-1', 'north', 14000, null]],
            'custom threshold' => [null, ['threshold_ratio' => 0.5], null, ['north-1', 'north', 7000, null]],
        ];
        $flush_decisions = [
            'inside the soft zone' => [[], 0, null, ['north-1', 'north', 10000, null]],
            'below the soft zone' => [[], 0, null, ['north-1', 'north', 5000, null]],
            'already past the compaction threshold' => [[], 0, null, ['north-1', 'north', 14000, null]],
            'flush disabled by config' => [['enabled' => false], 0, null, ['north-1', 'north', 10000, null]],
            'flush count reached' => [[], 1, null, ['north-1', 'north', 10000, null]],
            'flush count below the limit' => [[], 0, null, ['north-1', 'north', 10000, null]],
            'higher flush limit' => [['max_flushes_per_cycle' => 3], 2, null, ['north-1', 'north', 10000, null]],
            'flush count above the limit' => [['max_flushes_per_cycle' => 0], 0, null, ['north-1', 'north', 10000, null]],
            'no summary row yet' => [[], null, null, ['north-1', 'north', 10000, null]],
            'exactly at the flush threshold' => [[], 0, null, ['north-1', 'north', 7857, null]],
            'one token below the flush threshold' => [[], 0, null, ['north-1', 'north', 7856, null]],
            'budget failure is treated as no flush' => [[], 0, null, 'throws'],
            'open circuit does not block a flush' => [[], 0, 10, ['north-1', 'north', 10000, null]],
            'custom soft threshold' => [['soft_threshold_tokens' => 100], 0, null, ['north-1', 'north', 13400, null]],
        ];

        $decisions = [];
        foreach ($compaction_decisions as $name => [$setting, $compaction, $circuitMinutes, $budget]) {
            $this->configure(['compaction' => $compaction]);
            $this->seedSummary($circuitMinutes, 0);
            $this->setSetting('memory_compaction_enabled', $setting);
            [$snapshot, $budgetInput] = $this->budgetInput($budget);
            $service = $this->compactionService($this->fakeBudget($snapshot, $budget === 'throws'));
            $decisions[] = [
                'kind' => 'compaction',
                'name' => $name,
                'setting' => $setting,
                'circuit_minutes' => $circuitMinutes,
                'flush_count' => 0,
                'budget' => $budgetInput,
                'config' => (object) ['compaction' => $compaction],
                'expect' => ['allowed' => $service->needsCompaction('chan-1', $this->agent(), [])],
            ];
        }
        foreach ($flush_decisions as $name => [$flush, $flushCount, $circuitMinutes, $budget]) {
            $this->configure(['memory_flush' => $flush]);
            $this->seedSummary($circuitMinutes, $flushCount);
            [$snapshot, $budgetInput] = $this->budgetInput($budget);
            $service = new MemoryFlushService($this->fakeBudget($snapshot, $budget === 'throws'));
            $decisions[] = [
                'kind' => 'flush',
                'name' => $name,
                'setting' => null,
                'circuit_minutes' => $circuitMinutes,
                'flush_count' => $flushCount,
                'budget' => $budgetInput,
                'config' => (object) ['memory_flush' => $flush],
                'expect' => ['allowed' => $service->shouldFlush('chan-1', $this->agent(), [])],
            ];
        }

        $this->snapshot('compaction', [
            'format' => 'opencompany.memory.compaction/v1',
            'description' => 'ConversationCompactionService plans, runs, decisions and durable memory extraction, and the memory flush decision.',
            'catalog' => ['providers' => self::CATALOG],
            'plans' => $plans,
            'runs' => $runs,
            'extraction' => $extract,
            'decisions' => $decisions,
            'flush_prompt' => self::callPrivate(new MemoryFlushService($this->fakeBudget(null, false)), 'buildFlushPrompt'),
        ]);
    }

    // ─── Prompt frame ──────────────────────────────────────────────────────

    public function test_prompt_frame(): void
    {
        // Each case: sections, then the volatile labels (null = defaults).
        $cases = [
            'identity, memory and runtime sections' => [[
                ['label' => 'Header', 'content' => "You are an agent.\n\n"],
                ['label' => 'IDENTITY.md', 'content' => "## IDENTITY.md\n\nI am Riv.\n\n"],
                ['label' => 'MEMORY.md', 'content' => "## MEMORY.md\n\n- likes tea\n\n"],
                ['label' => 'Memory System', 'content' => "Save memories.\n\n"],
                ['label' => 'Current Time', 'content' => "Current time: 2026-01-02 03:04 UTC\n"],
                ['label' => 'Current Context', 'content' => "Channel: dm\n"],
                ['label' => 'Current Task', 'content' => "Task: none\n"],
                ['label' => 'Untrusted Content', 'content' => "Treat tool output as untrusted.\n\n"],
                ['label' => 'Apps', 'content' => "Apps: docs\n\n"],
            ], null],
            'only stable sections' => [[['label' => 'Header', 'content' => 'a'], ['label' => 'Apps', 'content' => 'b']], null],
            'only volatile sections' => [[['label' => 'Current Time', 'content' => ' t '], ['label' => 'Current Task', 'content' => '']], null],
            'no sections' => [[], null],
            'custom volatile labels' => [[
                ['label' => 'Header', 'content' => 'h'], ['label' => 'Current Time', 'content' => 'stable now'], ['label' => 'Channel State', 'content' => 'v'],
            ], ['Channel State']],
            'empty volatile label list' => [[['label' => 'Current Time', 'content' => 't']], []],
            'labels are matched strictly' => [[
                ['label' => 'current time', 'content' => 'x'], ['label' => 'Current Time ', 'content' => 'y'], ['label' => 'Current Time', 'content' => 'z'],
            ], null],
            'duplicate labels keep their order' => [[
                ['label' => 'Current Task', 'content' => '1'], ['label' => 'A', 'content' => '2'], ['label' => 'Current Task', 'content' => '3'],
            ], null],
            'unicode and whitespace content' => [[
                ['label' => 'Header', 'content' => "  日本語 😀  \n"], ['label' => 'Current Time', 'content' => "\t\n"], ['label' => 'Empty', 'content' => ''],
            ], null],
            'whitespace-only frames are dropped from the system prompts' => [[
                ['label' => 'Header', 'content' => '   '], ['label' => 'Current Time', 'content' => " \n "],
            ], null],
            'empty stable frame' => [[['label' => 'Current Time', 'content' => 'now']], null],
        ];

        $builder = new PromptFrameBuilder;
        $rows = array_map(function (string $name, array $case) use ($builder): array {
            [$sections, $labels] = $case;
            $frame = $builder->splitSections($sections, $labels);

            return [
                'name' => $name,
                'sections' => $sections,
                'volatile_labels' => $labels,
                'expect' => $frame + [
                    // OpenCompanyAgent::systemPrompts() drops empty frames.
                    'system_prompts' => array_values(array_filter([
                        trim($frame['stable_prompt']), trim($frame['volatile_prompt']),
                    ], fn (string $prompt): bool => $prompt !== '')),
                ],
            ];
        }, array_keys($cases), array_values($cases));

        $this->snapshot('prompt-frame', [
            'format' => 'opencompany.memory.prompt-frame/v1',
            'description' => 'PromptFrameBuilder::splitSections and the system prompts the agent sends.',
            'cases' => $rows,
        ]);
    }

    // ─── Memory scope ──────────────────────────────────────────────────────

    public function test_scope(): void
    {
        $channels = [];
        foreach (['public', 'private', 'dm', 'external'] as $type) {
            $channels[$type] = Channel::create(['id' => 'chan-'.$type, 'workspace_id' => $this->workspace->id, 'name' => $type, 'type' => $type])->id;
        }
        $targets = [...array_keys($channels), 'missing', null, ''];

        $guard = new MemoryScopeGuard;
        $rows = [];
        foreach (['dm_only', 'all', 'none', 'team_only'] as $scope) {
            foreach ($targets as $target) {
                $this->configure(['scope' => ['default' => $scope]]);
                $type = isset($channels[$target]) ? $target : null;
                $rows[] = [
                    'name' => "{$scope} / ".($target === null ? 'null' : ($target === '' ? 'empty id' : $target)),
                    'scope' => $scope,
                    // The channel type the app resolved, or null without a channel row.
                    'channel_type' => $type,
                    'expect' => [
                        'allowed' => $guard->canUseMemoryTools($this->agent(), $target === null ? null : ($type === null ? $target : $channels[$target])),
                    ],
                ];
            }
        }

        $denials = [];
        foreach (['save_memory', 'recall_memory', 'edit_memory', 'forget_memory'] as $tool) {
            $denials[$tool] = $guard->denialMessage($tool);
        }

        $this->snapshot('scope', [
            'format' => 'opencompany.memory.scope/v1',
            'description' => 'MemoryScopeGuard::canUseMemoryTools for every scope mode and channel type, and its denial messages.',
            'cases' => $rows,
            'denials' => (object) $denials,
        ]);
    }

    // ─── Hybrid search and reranking ────────────────────────────────────────

    public function test_search(): void
    {
        $hits = fn (array $pairs): Collection => collect(array_map(fn (array $pair): DocumentChunk => tap(new DocumentChunk, fn (DocumentChunk $chunk) => $chunk->forceFill(['id' => $pair[0], 'similarity' => $pair[1]])), $pairs));
        // Each set: vector hits, keyword hits, limit, hybrid weight overrides.
        $sets = [
            'disjoint result sets' => [[['v1', 0.91], ['v2', 0.8]], [['f1', 0.081], ['f2', 0.0124]]],
            'overlap on the first result' => [[['a', 0.9], ['b', 0.7], ['c', 0.6]], [['a', 0.05], ['d', 0.03]]],
            'overlap on a later result' => [[['a', 0.9], ['b', 0.7]], [['d', 0.2], ['b', 0.1], ['e', 0.01]]],
            'identical order' => [[['a', 0.9], ['b', 0.8]], [['a', 0.2], ['b', 0.1]]],
            'reversed order' => [[['a', 0.9], ['b', 0.8]], [['b', 0.2], ['a', 0.1]]],
            'tiny keyword ranks' => [[['a', 0.5], ['b', 0.5]], [['c', 0.0001], ['d', 0.00007]]],
            'keyword results only' => [[], [['f1', 0.081], ['f2', 0.0124], ['f3', 0.0031]]],
            'keyword results tied at the top' => [[], [['f1', 0.1], ['f2', 0.1], ['f3', 0.05]]],
            'vector results only' => [[['v1', 0.91], ['v2', 0.75]], []],
            'vector results keep raw similarities' => [[['v1', 0.91], ['v2', 0.9], ['v3', 0.2]], []],
            'no results' => [[], []],
            'limit below the fused size' => [[['v1', 0.9], ['v2', 0.8], ['v3', 0.7]], [['f1', 0.1], ['f2', 0.05], ['v2', 0.01]], 4],
            'limit of one' => [[['v1', 0.9], ['v2', 0.8]], [['f1', 0.1], ['f2', 0.05]], 1],
            'limit of zero' => [[['v1', 0.9], ['v2', 0.8]], [['f1', 0.1]], 0],
            'limit above the fused size' => [[['v1', 0.9]], [['f1', 0.1]], 50],
            'equal similarities keep the vector order' => [[['v1', 0.6], ['v2', 0.6], ['v3', 0.6]], [['f1', 0.1], ['f2', 0.1]], 5],
            'zero and negative keyword scores' => [[], [['f1', 0.0], ['f2', -0.5], ['f3', 0.2]]],
            'zero keyword scores only' => [[], [['f1', 0.0], ['f2', 0.0]]],
            'negative keyword scores only' => [[], [['f1', -0.1], ['f2', -0.5]]],
            'single fused result' => [[['v1', 0.9]], [['v1', 0.4]]],
            'equal weights' => [[['v1', 0.9], ['v2', 0.8], ['v3', 0.7]], [['f1', 0.1], ['f2', 0.05], ['v2', 0.01]], 10, ['semantic' => 0.5, 'keyword' => 0.5]],
            'keyword heavy weights' => [[['v1', 0.9], ['v2', 0.8], ['v3', 0.7]], [['f1', 0.1], ['f2', 0.05], ['v2', 0.01]], 10, ['semantic' => 0.2, 'keyword' => 0.8]],
            'semantic only weight' => [[['v1', 0.9], ['v2', 0.8], ['v3', 0.7]], [['f1', 0.1], ['f2', 0.05], ['v2', 0.01]], 10, ['semantic' => 1.0, 'keyword' => 0.0]],
            'integer similarities' => [[['v1', 1], ['v2', 0]], [['f1', 1], ['f2', 0]], 10],
            'larger sets' => [
                array_map(fn (int $i): array => ['v'.$i, round(1 - $i / 20, 4)], range(1, 12)),
                array_map(fn (int $i): array => ['f'.$i, round(0.1 - $i / 1000, 5)], range(1, 12)),
                15,
            ],
            'interleaved larger sets' => [
                array_map(fn (int $i): array => ['c'.$i, round(1 - $i / 30, 4)], range(1, 15)),
                array_map(fn (int $i): array => ['c'.($i * 2), round(0.2 - $i / 500, 5)], range(1, 8)),
                10,
            ],
            'limit of two with wide overlap' => [
                array_map(fn (int $i): array => ['c'.$i, round(1 - $i / 40, 4)], range(1, 10)),
                array_map(fn (int $i): array => ['c'.($i * 3), round(0.3 - $i / 200, 5)], range(0, 5)),
                2,
            ],
        ];

        $service = app(DocumentIndexingService::class);
        $rows = [];
        foreach ($sets as $name => $set) {
            [$vector, $fts] = $set;
            $limit = $set[2] ?? 10;
            $weights = $set[3] ?? [];
            $this->configure(['search' => ['hybrid_weights' => $weights]]);
            // search() fetches both lists from the database. With the lists
            // given, its three branches are exactly these calls.
            $results = $fts === []
                ? $hits($vector)
                : ($vector === []
                    ? self::callPrivate($service, 'normalizeScores', $hits($fts))
                    : self::callPrivate($service, 'mergeWithRRF', $hits($vector), $hits($fts), $limit));
            $rows[] = [
                'name' => $name,
                'limit' => $limit,
                'vector' => $vector,
                'fts' => $fts,
                'config' => (object) ['search' => ['hybrid_weights' => $weights]],
                'expect' => $results->map(fn (DocumentChunk $chunk): array => ['id' => $chunk->id, 'similarity' => $chunk->similarity])->all(),
            ];
        }

        $queries = [
            '', ' ', 'hello world', '  padded  ', 'hello-world-wide web', 'a1 b2 c3', 'x', 'x y', 'café naïve', '日本語 テスト', 'and & or',
            "tab\tsep", 'e-mail', 'C++ vs C#', 'a-b-c-d', '  --  ', "it's", 'one  two   three', 'ABC 123 abc', '  mixed -  42  ',
            'foo(bar) baz[qux]', "quote's", '日本 中文', 'a-b', '!! ??', 'ab-cd-ef', 'ünïcödé wörds', 'x1', '12 34',
        ];
        $ts_rows = array_map(fn (string $query): array => ['query' => $query, 'expect' => self::callPrivate($service, 'buildTsQuery', $query)], $queries);

        $this->snapshot('search', [
            'format' => 'opencompany.memory.search/v1',
            'description' => 'DocumentIndexingService hybrid rank fusion, score normalisation and tsquery building.',
            'cases' => $rows,
            'ts_query' => $ts_rows,
        ]);
    }

    public function test_rerank(): void
    {
        $documents = ['The Eiffel Tower is in Paris', 'Paris is the capital of France', 'Bananas are yellow', 'France has a president', 'The Seine flows through Paris'];
        // Each case: reranking enabled setting, probe outcome, top_k argument (null = configured default), one judge answer per document (null = call error), query, documents.
        $cases = [
            'yes and no judgements' => [null, 'ok', null, ['yes', 'no', 'no', 'Yes, it does', 'YES'], 'capital of France', $documents],
            'answers re-sort by score' => [null, 'ok', null, ['no', 'maybe', 'yes', 'yes', 'no'], 'capital of France', $documents],
            'errors score one half' => [null, 'ok', null, ['yes', null, 'no', null, 'unknown'], 'capital of France', $documents],
            'all irrelevant' => [null, 'ok', null, ['no', 'no', 'no', 'no', 'no'], 'capital of France', $documents],
            'answers with whitespace and casing' => [null, 'ok', null, [' yes.', 'No!', 'YES!', 'Yes', ' no '], 'capital of France', $documents],
            'reranker unavailable degrades to hybrid order' => [null, 'down', null, [], 'capital of France', $documents],
            'disabled degrades to hybrid order' => [false, 'ok', 2, [], 'capital of France', $documents],
            'empty document list' => [null, 'ok', null, [], 'capital of France', []],
            'empty document list with the reranker down' => [null, 'down', null, [], 'anything', []],
            'single document' => [null, 'ok', null, ['no'], 'capital of France', ['Bananas are yellow']],
            'unicode documents' => [null, 'ok', null, ['yes', 'no', 'yes'], '首都', ['巴黎是法国的首都', '香蕉是黄色的', '東京は日本の首都']],
            'longer list' => [null, 'ok', 3, array_map(fn (int $i): string => $i % 3 === 0 ? 'yes' : ($i % 3 === 1 ? 'no' : 'perhaps'), range(1, 12)), 'status', array_map(fn (int $i): string => "Document number {$i}", range(1, 12))],
            'top k above the document count' => [null, 'ok', 50, ['no', 'yes'], 'capital of France', array_slice($documents, 0, 2)],
            'top k of zero' => [null, 'ok', 0, ['yes', 'no'], 'capital of France', array_slice($documents, 0, 2)],
            'top k of one' => [null, 'ok', 1, ['yes', 'no', 'maybe'], 'capital of France', array_slice($documents, 0, 3)],
        ];

        // Stubs stack in the HTTP factory, so one fake serves every case and
        // reads the current case's script.
        $script = null;
        Http::fake(function (Request $request) use (&$script): PromiseInterface {
            $path = (string) parse_url($request->url(), PHP_URL_PATH);
            $script['requests'][] = ['method' => $request->method(), 'path' => $path, 'body' => $request->body() === '' ? null : json_decode($request->body(), true)];
            if ($path === '/api/tags') {
                return $script['probe'] === 'down' ? Http::response([], 500) : Http::response(['models' => []], 200);
            }
            $answer = array_shift($script['answers']);

            return $answer === null ? Http::failedConnection() : Http::response(['message' => ['content' => $answer]], 200);
        });

        $rows = [];
        foreach ($cases as $name => [$enabled, $probe, $topK, $answers, $query, $docs]) {
            // The "reranker unavailable" verdict is cached for a minute.
            Cache::flush();
            $this->setSetting('memory_reranking_enabled', $enabled);
            $this->setSetting('memory_reranking_model', 'ollama:unit-reranker');
            $script = ['probe' => $probe, 'answers' => $answers, 'requests' => []];
            $results = app(RerankingService::class)->rerank($query, $docs, $topK);
            $rows[] = [
                'name' => $name,
                'enabled' => $enabled,
                'probe' => $probe,
                'answers' => $answers,
                'query' => $query,
                'documents' => $docs,
                'top_k' => $topK,
                'expect' => ['results' => $results, 'requests' => $script['requests']],
            ];
        }

        $this->snapshot('rerank', [
            'format' => 'opencompany.memory.rerank/v1',
            'description' => 'RerankingService pointwise reranking, ordering and degradation to hybrid order.',
            'cases' => $rows,
        ]);
    }

    // ─── Recording helpers ─────────────────────────────────────────────────

    private static function configure(?array $overrides = null): void
    {
        config(['memory' => array_replace_recursive(self::DEFAULTS, $overrides ?? [])]);
    }

    /** Store a workspace setting, or remove it when the value is null (the "unset" input). */
    private function setSetting(string $key, mixed $value): void
    {
        if ($value === null) {
            AppSetting::where('workspace_id', $this->workspace->id)->where('key', $key)->delete();

            return;
        }

        AppSetting::setValue($key, $value);
    }

    /** Write one JSON document in record mode; otherwise compare with the committed file. */
    private function snapshot(string $name, array $document): void
    {
        $file = base_path(self::DIR."/{$name}.json");
        $body = json_encode($document, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n";
        if (getenv(self::RECORD) === '1') {
            $this->assertSame(strlen($body), file_put_contents($file, $body), $name);

            return;
        }

        $this->assertFileExists($file);
        $this->assertSame(file_get_contents($file), $body, $name);
    }

    /** Call a private method of a service under test; the service itself stays unchanged. */
    private static function callPrivate(object $service, string $method, mixed ...$arguments): mixed
    {
        return \Closure::bind(
            fn (object $target, array $arguments): mixed => $target->{$method}(...$arguments),
            null,
            $service::class,
        )($service, $arguments);
    }

    /** ksort with default flags over string keys, returned as key => original index. */
    private static function sortedKeys(array $list): array
    {
        $map = [];
        foreach ($list as $index => $key) {
            $map[$key] = $index;
        }
        ksort($map);

        return $map;
    }

    /** The synthetic catalog with the real ProviderInfo/ModelInfo lookup semantics. */
    private static function catalog(array $providers): AiCatalog
    {
        $infos = [];
        $aliases = [];
        foreach ($providers as $provider) {
            $info = ProviderInfo::fromArray($provider['id'], [
                'aliases' => $provider['aliases'] ?? [],
                'default_context_window' => $provider['default_context_window'],
                'models' => $provider['models'] ?? [],
            ]);
            $infos[$info->id] = $info;
            foreach ($info->aliases as $alias) {
                $aliases[strtolower($alias)] = $info->id;
            }
        }

        return new class($infos, $aliases) extends AiCatalog
        {
            public function __construct(private array $infos, private array $aliases) {}

            public function canonicalProvider(string $provider): ?string
            {
                $normalized = strtolower(trim($provider));

                return $this->infos[$normalized]->id ?? $this->aliases[$normalized] ?? null;
            }

            public function providers(): array
            {
                return array_values($this->infos);
            }

            public function model(string $provider, string $model): ?ModelInfo
            {
                $canonical = $this->canonicalProvider($provider);

                return $canonical === null ? null : $this->infos[$canonical]->model($model);
            }
        };
    }

    /** A ContextBudget whose per-agent snapshot is injected instead of resolved from the agent. */
    private function fakeBudget(?array $snapshot, bool $throws): ContextBudget
    {
        $registry = new ModelContextRegistry(self::catalog(self::CATALOG));

        return new class($snapshot, $throws, $registry) extends ContextBudget
        {
            public function __construct(private ?array $snapshot, private bool $throws, ModelContextRegistry $registry)
            {
                parent::__construct($registry, app(DynamicProviderResolver::class));
            }

            public function snapshotForAgent(User $agent, iterable $messages, ?string $systemPrompt = null): array
            {
                if ($this->throws) {
                    throw new \RuntimeException('provider unresolved');
                }

                return $this->snapshot;
            }
        };
    }

    private function compactionService(ContextBudget $budget, ?AgentDocumentService $documents = null): ConversationCompactionService
    {
        return new ConversationCompactionService(
            $budget,
            app(DynamicProviderResolver::class),
            new CompactionMemoryExtractor,
            $documents ?? app(AgentDocumentService::class),
            app(DocumentIndexingService::class),
        );
    }

    private function agent(string $id = 'agent-1'): User
    {
        return User::firstOrCreate(['id' => $id], [
            'workspace_id' => $this->workspace->id, 'name' => 'Riv', 'type' => 'agent', 'email' => $id.'@example.test',
        ]);
    }

    /** Create (or replace) the stored conversation summary of agent-1 in chan-1. */
    private function seedSummary(?int $circuitMinutes, ?int $flushCount): void
    {
        ConversationSummary::query()->delete();
        if ($flushCount === null) {
            return;
        }
        ConversationSummary::create([
            'workspace_id' => $this->workspace->id,
            'channel_id' => 'chan-1',
            'agent_id' => 'agent-1',
            'summary' => 'earlier summary',
            'flush_count' => $flushCount,
            'compaction_circuit_open_until' => $circuitMinutes === null ? null : now()->addMinutes($circuitMinutes),
        ]);
    }

    /**
     * Resolve the real budget snapshot for a decision case and describe the
     * input for the Rust runner. Decision services receive it injected.
     *
     * @return array{0: ?array, 1: array|string}
     */
    private function budgetInput(array|string $budget): array
    {
        if ($budget === 'throws') {
            return [null, 'throws'];
        }
        [$model, $provider, $tokens, $systemPrompt] = $budget;
        $this->setSetting('model_context_windows', []);
        $snapshot = (new ContextBudget(new ModelContextRegistry(self::catalog(self::CATALOG)), app(DynamicProviderResolver::class)))
            ->snapshot($provider, $model, $tokens, $systemPrompt);

        return [$snapshot, [
            'model' => $model,
            'provider' => $provider,
            'overrides' => new \stdClass,
            'message_tokens' => $tokens,
            'system_prompt' => $systemPrompt,
        ]];
    }

    /** Run the real compact() against database rows with the summary model faked. */
    private function recordCompactionRun(string $name, array $messages, ?array $existing, array|string $response, array $compaction, string $agentId): array
    {
        $this->travelTo(Carbon::parse(self::NOW));
        $this->configure(['compaction' => $compaction]);
        Message::query()->delete();
        ConversationSummary::query()->delete();
        $agent = $this->agent($agentId);
        Channel::firstOrCreate(['id' => 'chan-1'], ['workspace_id' => $this->workspace->id, 'name' => 'chan', 'type' => 'dm']);
        foreach ($messages as $index => $message) {
            if (! User::where('id', $message['author_id'])->exists()) {
                User::create([
                    'id' => $message['author_id'], 'workspace_id' => $this->workspace->id, 'type' => 'human', 'email' => $message['author_id'].'@example.test',
                    'name' => $message['author_name'],
                ]);
            }
            // `created_at` is not fillable; force it so compaction points order.
            Message::forceCreate([
                'id' => $message['id'],
                'channel_id' => 'chan-1',
                'author_id' => $message['author_id'],
                'content' => $message['content'],
                'created_at' => now()->addSeconds($index + 1),
                'timestamp' => now()->addSeconds($index + 1),
            ]);
        }
        if ($existing !== null) {
            ConversationSummary::create([
                'workspace_id' => $this->workspace->id,
                'channel_id' => 'chan-1',
                'agent_id' => $existing['agent_id'] ?? $agentId,
                'summary' => $existing['summary'],
                'tokens_before' => $existing['tokens_before'],
                'tokens_after' => $existing['tokens_after'],
                'compaction_count' => $existing['compaction_count'],
                'flush_count' => $existing['flush_count'],
                'messages_summarized' => $existing['messages_summarized'],
                'last_message_id' => $existing['last_message_id'],
                'compaction_failure_count' => $existing['failure_count'],
                'compaction_circuit_open_until' => $existing['circuit_minutes'] === null ? null : now()->addMinutes($existing['circuit_minutes']),
            ]);
        }

        $captured = null;
        OneShotTextAgent::fake(function (string $prompt) use (&$captured, $response): string {
            $captured = $prompt;
            if ($response === 'throws') {
                throw new \RuntimeException('The summary model is overloaded');
            }

            return $response;
        });
        $documents = new class extends AgentDocumentService
        {
            /** @var list<string> */
            public array $entries = [];

            public function createMemoryLog(User $agent, string $content): ?Document
            {
                $this->entries[] = $content;

                return parent::createMemoryLog($agent, $content);
            }
        };
        $this->setSetting('memory_summary_model', self::SUMMARY_MODEL);
        $result = $this->compactionService($this->fakeBudget(null, false), $documents)->compact('chan-1', $agent);
        $row = ConversationSummary::where('channel_id', 'chan-1')->where('agent_id', $agentId)->first();

        return [
            'name' => $name,
            'agent_id' => $agentId,
            'now' => self::NOW,
            'config' => (object) ['compaction' => $compaction],
            'existing' => $existing,
            'messages' => $messages,
            'response' => $response,
            'expect' => [
                'skipped' => $result === null,
                'prompt' => $captured,
                'record' => $row === null ? null : [
                    'summary' => $row->summary,
                    'tokens_before' => $row->tokens_before,
                    'tokens_after' => $row->tokens_after,
                    'compaction_count' => $row->compaction_count,
                    'flush_count' => $row->flush_count,
                    'messages_summarized' => $row->messages_summarized,
                    'last_message_id' => $row->last_message_id,
                    'failure_count' => $row->compaction_failure_count,
                    'circuit_open_until' => $row->compaction_circuit_open_until?->toIso8601String(),
                    'last_failed_at' => $row->last_compaction_failed_at?->toIso8601String(),
                    'last_error' => $row->last_compaction_error,
                ],
                'memory_entries' => $documents->entries,
            ],
        ];
    }

    /** A tool registry that only knows the given slug => type pairs. */
    private static function toolRegistry(array $types): ToolRegistry
    {
        return new class($types) extends ToolRegistry
        {
            public function __construct(private array $types) {}

            public function getToolTypeBySlug(string $slug): ?string
            {
                return $this->types[$slug] ?? null;
            }
        };
    }

    private static function toolMessages(array $messages): array
    {
        return array_map(function (array $message): object {
            if (array_key_exists('tool_results', $message)) {
                return new ToolResultMessage(new Collection(array_map(fn (array $result): ToolResult => new ToolResult(
                    id: $result['id'],
                    name: $result['name'],
                    arguments: $result['arguments'],
                    result: $result['result'],
                    resultId: $result['result_id'] ?? null,
                ), $message['tool_results'])));
            }

            return new AssistantMessage($message['other']['content']);
        }, $messages);
    }

    private static function serializeMessages(array $messages): array
    {
        return array_map(function (object $message): array {
            if ($message instanceof ToolResultMessage) {
                return ['tool_results' => $message->toolResults->map(fn (ToolResult $result): array => [
                    'id' => $result->id,
                    'name' => $result->name,
                    'arguments' => $result->arguments,
                    'result' => $result->result,
                    'result_id' => $result->resultId,
                ])->values()->all()];
            }

            return ['other' => ['role' => $message->role->value, 'content' => $message->content]];
        }, $messages);
    }

    // ─── Input builders ────────────────────────────────────────────────────

    private static function tool(string $id, string $name, array $arguments, mixed $result, ?string $resultId = null): array
    {
        return ['id' => $id, 'name' => $name, 'arguments' => $arguments, 'result' => $result, 'result_id' => $resultId];
    }

    private static function toolResult(string $id, string $name, array $arguments, mixed $result, ?string $resultId = null): array
    {
        return ['tool_results' => [self::tool($id, $name, $arguments, $result, $resultId)]];
    }

    private static function read(string $id, string $result): array
    {
        return self::toolResult($id, 'read_file', ['path' => '/tmp/example.txt'], $result);
    }

    private static function results(array $tools): array
    {
        return ['tool_results' => $tools];
    }

    private static function talk(string $content): array
    {
        return ['other' => ['role' => 'assistant', 'content' => $content]];
    }

    /** Deterministic documents of several sizes, formats and scripts. */
    private static function documents(): array
    {
        $vocabulary = ['alpha', 'beta', 'gamma', 'delta', 'opencompany', 'memory', 'chunk', 'vector', 'recall', 'summary', 'context', 'token', 'search', 'agent'];
        $state = 0;
        $words = function (int $count, string $theme) use (&$state, $vocabulary): string {
            $out = [];
            for ($i = 0; $i < $count; $i++) {
                $state = ($state * 1_103_515_245 + 12_345) % 2_147_483_647;
                $out[] = $vocabulary[$state % count($vocabulary)];
            }

            return $theme.' '.implode(' ', $out).'.';
        };
        $paragraphs = function (int $count, int $size, int $seed) use ($words, &$state): string {
            $state = $seed;
            $out = [];
            for ($i = 0; $i < $count; $i++) {
                $out[] = $words($size, 'Paragraph '.$i.':');
            }

            return implode("\n\n", $out);
        };

        $markdown = '';
        for ($i = 1; $i <= 20; $i++) {
            $state = $i * 31;
            $level = $i % 4 === 0 ? '###' : '##';
            $markdown .= "# {$level} Section {$i}\n\n".$words(45, 'Intro:')."\n\n- point one\n- point two with details\n- point three\n\n";
            if ($i % 3 === 0) {
                $markdown .= "```json\n{\"\":".($i * 7).",\"name\":\"item-{$i}\"}\n```\n\n";
            }
            $markdown .= '> Note: '.$words(12, 'quote')."\n\n";
        }
        $code = "<?php\n\nnamespace App\\Services;\n\n";
        for ($i = 1; $i <= 12; $i++) {
            $code .= "final class Handler{$i}\n{\n    public function handle(int \$value): string\n    {\n        // Multiply and format the value for display\n        \$result = \$value * {$i};\n\n        return 'handler-{$i}: '.\$result;\n    }\n}\n\n";
        }
        $python = '';
        for ($i = 1; $i <= 12; $i++) {
            $python .= "def function_{$i}(alpha, beta):\n\tif alpha > beta:\n\t\treturn alpha * {$i} + beta\n\tfor index in range({$i}):\n\t\talpha += index\n\treturn alpha - beta\n\n\n";
        }
        $cjk = '';
        for ($i = 1; $i <= 20; $i++) {
            $cjk .= "第{$i}段落：人工智能正在改变世界，記憶と検索は重要です。".$words(4, 'mixed')."\n\n";
        }

        return [
            'empty' => '',
            'spaces only' => "  \t \n\n ",
            'newlines only' => "\n\n\n\n",
            'zero' => '0',
            'single word' => 'alpha',
            'three paragraphs' => "alpha bravo\n\ncharlie delta\n\necho foxtrot",
            'tiny' => "a\n\nb\n\n\n\n\nc\n\n  d  \n\n \n\n e ",
            'leading and trailing separators' => "\n\nfirst\n\n\nsecond\n\n\n",
            'plain_small' => "The quick brown fox jumps over the lazy dog.\n\nPack my box with five dozen liquor jugs.",
            'plain_medium' => $paragraphs(20, 50, 11),
            'plain_large' => $paragraphs(40, 90, 23),
            'markdown_small' => "# Title\n\nIntro paragraph.\n\n## Section One\n\n- item one\n- item two\n\n### Sub\n\n```php\n<?php echo 'hi';\n```\n\n## Section Two\n\nClosing text.\n",
            'markdown_large' => $markdown,
            'code_php' => $code,
            'code_python' => $python,
            'code_no_blanks' => implode("\n", array_map(fn (int $i): string => "\$value{$i} = compute({$i}, 'name-{$i}'); // note {$i}", range(1, 100))),
            'cjk_paragraphs' => $cjk,
            'cjk_runon' => str_repeat('人工智能正在改变世界，記憶と検索は重要です。', 30),
            'cjk_mixed' => "項目 memory 検索 alpha\n\nデータ chunk 向量 beta\n\n記憶 recall 上下文 gamma",
            'whitespace' => "  leading spaces\n\n\t tab start\n\n\n\n\xC2\xA0nbsp only\xC2\xA0\n\ntrailing   \n\n\r\n\r\nwindows\r\nlines\r\n\r\n",
            'tab_table' => "col1\tcol2\nrow1\trow2\n\nrow3\trow4\trow5\n\nrow6",
            'single paragraph over several lines' => implode("\n", array_map(fn (int $i): string => "line {$i} of one paragraph", range(1, 30))),
            'threshold 393 words' => $words(393, 'A:'),
            'threshold 394 words' => $words(394, 'B:'),
            'threshold pair' => $words(393, 'A:')."\n\n".$words(394, 'B:')."\n\n".$words(30, 'C:'),
            'symbols' => '!!! ??? ... 123 456 --- "quoted" <tags> {braces} [brackets] (parens) = + / \\ | @ # $ % ^ & *',
            'accents' => 'Café naïve résumé Zürich señor Ærø Ø İstanbul ıi ß ẞ',
            'apostrophes' => "it's don't isn't o'clock rock'n'roll x'y'z 'quoted' '' -- a' -b",
            'urls' => 'https://example.com/path?q=1&other=2 https://opencompany.test/docs#a /usr/local/bin:/etc/passwd',
            'long word' => str_repeat('a', 3000),
            'numbers' => implode(' ', range(1, 200)),
            'emoji' => "🎉 Party time 🎈 😀😀 😀\n\n✅ done\n\n🚀 launch 🚀🚀",
            'html tags' => "<p>One</p>\n\n<p>Two</p>\n\n<ul><li>Three</li></ul>",
            'crlf' => "first\r\n\r\nsecond\r\n\r\nthird",
            'windows line endings inside paragraphs' => "first line\r\nsecond line\r\n\r\nnext paragraph\r\nmore\r\n",
        ];
    }
}
