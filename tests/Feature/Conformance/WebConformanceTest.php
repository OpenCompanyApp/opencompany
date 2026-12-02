<?php

namespace Tests\Feature\Conformance;

use App\Agents\Tools\Web\WebFetchTool;
use App\Agents\Tools\Web\WebSearchTool;
use App\Domain\Web\Cache\WebResultCache;
use App\Domain\Web\Exceptions\WebFetchPermanentException;
use App\Domain\Web\Exceptions\WebProviderException;
use App\Domain\Web\Extraction\HtmlPageExtractor;
use App\Domain\Web\Extraction\MarkdownPageExtractor;
use App\Domain\Web\Managers\WebFetchProviderManager;
use App\Domain\Web\Managers\WebSearchProviderManager;
use App\Domain\Web\Providers\AnthropicNativeSearchProvider;
use App\Domain\Web\Providers\BraveProvider;
use App\Domain\Web\Providers\ExaProvider;
use App\Domain\Web\Providers\Fetch\DirectFetchProvider;
use App\Domain\Web\Providers\Fetch\ZaiReaderFetchProvider;
use App\Domain\Web\Providers\FirecrawlProvider;
use App\Domain\Web\Providers\JinaProvider;
use App\Domain\Web\Providers\OpenAiNativeSearchProvider;
use App\Domain\Web\Providers\ParallelProvider;
use App\Domain\Web\Providers\PerplexityProvider;
use App\Domain\Web\Providers\Search\ZaiMcpSearchProvider;
use App\Domain\Web\Providers\SearxngProvider;
use App\Domain\Web\Providers\TavilyProvider;
use App\Domain\Web\Safety\WebAccessPolicy;
use App\Domain\Web\Safety\WebRequestGuard;
use App\Domain\Web\Support\WebCredentialResolver;
use App\Domain\Web\Support\WebToolFormatter;
use App\Domain\Web\Usage\WebUsageRecorder;
use App\Domain\Web\ValueObjects\WebFetchRequest;
use App\Domain\Web\ValueObjects\WebSearchRequest;
use App\Models\AppSetting;
use App\Models\IntegrationSetting;
use App\Models\User;
use App\Models\WebUsageEvent;
use Carbon\Carbon;
use Carbon\CarbonInterface;
use GuzzleHttp\Promise\PromiseInterface;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Client\Request;
use Illuminate\JsonSchema\JsonSchemaTypeFactory;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Str;
use Laravel\Ai\Tools\Request as ToolRequest;
use Ramsey\Uuid\Uuid;
use Ramsey\Uuid\UuidInterface;
use ReflectionMethod;
use RuntimeException;
use Tests\TestCase;
use Throwable;

/**
 * Records the PHP web search and fetch runtime against scripted HTTP responses.
 *
 * The same test checks the recorded vectors by default. Record mode is explicit
 * so running the PHP suite cannot bless changes to the web contract. No request
 * leaves the process: HTTP is faked, DNS is answered by a fixed table and the
 * clock, identities and cache are deterministic.
 */
final class WebConformanceTest extends TestCase
{
    use RefreshDatabase;

    private const FORMAT = 'opencompany.web/v1';

    private const NOW = '2026-01-03T03:04:05+00:00';

    /** Every host resolves here unless a case's guard table says otherwise. */
    public const PUBLIC_IP = '93.184.216.34';

    /** @var list<array<string, mixed>> */
    private array $requests = [];

    /** @var list<array<string, mixed>> */
    private array $scripted = [];

    /** @var list<array<string, mixed>> */
    private array $cacheOps = [];

    /** @var array<string, mixed> */
    private array $cacheStore = [];

    protected function setUp(): void
    {
        // Pinned identities and clock make usage rows and cache TTLs reproducible.
        $sequence = 0;
        Str::createUuidsUsing(function () use (&$sequence): UuidInterface {
            return Uuid::fromString('00000000-0000-0000-0000-'.str_pad((string) ++$sequence, 12, '0', STR_PAD_LEFT));
        });

        parent::setUp();

        $this->travelTo(Carbon::parse(self::NOW));

        Cache::shouldReceive('get')->andReturnUsing(function (string $key): mixed {
            $this->cacheOps[] = ['op' => 'get', 'key' => $key, 'hit' => array_key_exists($key, $this->cacheStore)];

            return $this->cacheStore[$key] ?? null;
        });
        Cache::shouldReceive('put')->andReturnUsing(function (string $key, mixed $value, CarbonInterface $when): bool {
            $this->cacheStore[$key] = $value;
            $this->cacheOps[] = ['op' => 'put', 'key' => $key, 'ttl' => $when->getTimestamp() - Carbon::now()->getTimestamp()];

            return true;
        });

        // Registered once: every fake stacks its callbacks, so cases only swap the script.
        Http::fake(fn (Request $request): PromiseInterface => $this->respond($request));
    }

    protected function tearDown(): void
    {
        Str::createUuidsNormally();
        $this->travelBack();

        parent::tearDown();
    }

    /** Request building and response parsing of every provider adapter. */
    public function test_provider_vectors(): void
    {
        $cases = [];
        foreach (WebConformanceCases::providerCases() as $name => $case) {
            $cases[] = $this->runProviderCase($name, $case);
        }

        $this->snapshot('providers', [
            'format' => self::FORMAT,
            'context' => $this->context(),
            'defaults' => ['config' => (object) WebConformanceCases::baseConfig()],
            'cases' => $cases,
        ]);
    }

    /** HTML to markdown, markdown outline and sections, markdown to plain text. */
    public function test_extraction_vectors(): void
    {
        $html = app(HtmlPageExtractor::class);
        $markdown = new MarkdownPageExtractor;

        $cases = [];
        foreach (WebConformanceCases::extractionCases() as $name => $case) {
            $output = match ($case['kind']) {
                'html' => (fn () => $html->extract($case['input'], $case['url']))(),
                'markdown' => (fn () => $markdown->extract($case['input'], $case['title'] ?? null, $case['metadata'] ?? []))(),
                'plain_text' => (fn () => $markdown->markdownToPlainText($case['input']))(),
            };

            $cases[] = [
                'name' => $name,
                'kind' => $case['kind'],
                'input' => $case['input'],
                'url' => $case['url'] ?? null,
                'title' => $case['title'] ?? null,
                'metadata' => $case['metadata'] ?? null,
                'output' => $case['kind'] === 'plain_text'
                    ? ['text' => $output]
                    : [
                        'title' => $output->title,
                        'metadata' => (object) $output->metadata,
                        'outline' => $output->outline,
                        'sections' => (object) $output->sections,
                        'full_content' => $output->fullContent,
                    ],
            ];
        }

        $this->snapshot('extraction', ['format' => self::FORMAT, 'cases' => $cases]);
    }

    /** Workspace domain policy: which hosts and URLs a workspace may reach. */
    public function test_policy_vectors(): void
    {
        $hosts = [];
        foreach (WebConformanceCases::policyHostCases() as $name => $case) {
            config(['web' => WebConformanceCases::baseConfig()]);
            config($case['config'] ?? []);

            $hosts[] = [
                'name' => $name,
                'config' => (object) ($case['config'] ?? []),
                'allowed' => $case['allowed'],
                'blocked' => $case['blocked'],
                'host' => $case['host'],
                'allows_host' => app(WebAccessPolicy::class)->allowsHost($case['host'], $case['allowed'], $case['blocked']),
            ];
        }

        $urls = [];
        foreach (WebConformanceCases::policyUrlCases() as $name => $case) {
            config(['web' => WebConformanceCases::baseConfig()]);
            config($case['config'] ?? []);

            $allows = app(WebAccessPolicy::class)->allowsUrl($case['url'], $case['allowed'], $case['blocked']);
            $error = null;

            try {
                app(WebAccessPolicy::class)->assertUrlAllowed($case['url'], $case['allowed'], $case['blocked']);
            } catch (WebFetchPermanentException $exception) {
                $error = $exception->getMessage();
            }

            $urls[] = [
                'name' => $name,
                'config' => (object) ($case['config'] ?? []),
                'allowed' => $case['allowed'],
                'blocked' => $case['blocked'],
                'url' => $case['url'],
                'allows_url' => $allows,
                'error' => $error,
            ];
        }

        $this->snapshot('policy', [
            'format' => self::FORMAT,
            'host_cases' => $hosts,
            'url_cases' => $urls,
        ]);
    }

    /** Workspace credential precedence over the static catalog. */
    public function test_credential_vectors(): void
    {
        $cases = [];

        foreach (WebConformanceCases::credentialCases() as $name => $case) {
            IntegrationSetting::query()->delete();
            config(['web' => WebConformanceCases::baseConfig()]);
            config($case['config'] ?? []);

            foreach ($case['settings'] ?? [] as $row) {
                IntegrationSetting::query()->create($row + [
                    'id' => Str::uuid()->toString(),
                    'workspace_id' => $this->workspace->id,
                ]);
            }

            $resolver = app(WebCredentialResolver::class);
            $provider = $case['provider'];

            $cases[] = [
                'name' => $name,
                'config' => (object) ($case['config'] ?? []),
                'settings' => $case['settings'] ?? [],
                'provider' => $provider,
                'expect' => [
                    'api_key' => $resolver->apiKey($provider),
                    'base_url' => $resolver->baseUrl($provider),
                    'search_url' => $resolver->baseUrl($provider, 'search_url'),
                    'remote_url' => $resolver->baseUrl($provider, 'remote_url'),
                    'is_configured' => $resolver->isConfigured($provider),
                ],
            ];
        }

        $this->snapshot('credentials', ['format' => self::FORMAT, 'cases' => $cases]);
    }

    /** Cache keys and usage request hashes are PHP json_encode digests. */
    public function test_cache_vectors(): void
    {
        // The digest functions are private: reflection records the real bytes they hash.
        $keyOf = new ReflectionMethod(WebResultCache::class, 'key');
        $hashOf = new ReflectionMethod(WebUsageRecorder::class, 'requestHash');
        $cache = app(WebResultCache::class);
        $recorder = app(WebUsageRecorder::class);

        $keys = [];
        $hashes = [];

        foreach (WebConformanceCases::cacheKeyCases() as $name => $case) {
            // Without a request workspace the key falls back to the bound workspace, if any.
            if ($case['workspace_id'] === null) {
                app()->forgetInstance('currentWorkspace');
            }

            $keys[] = [
                'name' => $name,
                'capability' => $case['capability'],
                'provider' => $case['provider'],
                'payload' => $case['payload'],
                'workspace_id' => $case['workspace_id'],
                'key' => $keyOf->invoke($cache, $case['capability'], $case['provider'], $case['payload'], $case['workspace_id']),
            ];
            $hashes[] = ['name' => $name, 'payload' => $case['payload'], 'hash' => $hashOf->invoke($recorder, $case['payload'])];

            if ($case['workspace_id'] === null) {
                app()->instance('currentWorkspace', $this->workspace);
            }
        }

        $this->snapshot('cache', [
            'format' => self::FORMAT,
            'keys' => $keys,
            'request_hashes' => $hashes,
        ]);
    }

    /** Provider selection, fallback, cache, usage recording and domain filtering. */
    public function test_manager_vectors(): void
    {
        $cases = [];

        foreach (WebConformanceCases::managerCases() as $name => $case) {
            $cases[] = $this->runManagerCase($name, $case);
        }

        $this->snapshot('managers', [
            'format' => self::FORMAT,
            'context' => $this->context(),
            'assets' => WebConformanceCases::assets(),
            'cases' => $cases,
        ]);
    }

    /** The agent-facing tool output: mode selection, chunking and formatting. */
    public function test_tool_vectors(): void
    {
        $cases = [];

        foreach (WebConformanceCases::toolCases() as $name => $case) {
            $cases[] = $this->runToolCase($name, $case);
        }

        $factory = new JsonSchemaTypeFactory;
        $schemas = [];
        foreach ([new WebSearchTool($this->toolAgent(), app(WebSearchProviderManager::class), new WebToolFormatter), new WebFetchTool($this->toolAgent(), app(WebFetchProviderManager::class), new WebToolFormatter, new MarkdownPageExtractor)] as $tool) {
            $schemas[$tool instanceof WebSearchTool ? 'web_search' : 'web_fetch'] = $factory->object($tool->schema($factory))->toArray();
        }

        $this->snapshot('tools', [
            'format' => self::FORMAT,
            'context' => $this->context(),
            'assets' => WebConformanceCases::assets(),
            'schemas' => $schemas,
            'cases' => $cases,
        ]);
    }

    /** PHP string and JSON primitives the Rust port reproduces byte for byte. */
    public function test_compat_vectors(): void
    {
        $flags = ENT_QUOTES | ENT_HTML5;
        $entities = [];
        foreach (WebConformanceCases::entityInputs() as $input) {
            $entities[] = ['input' => $input, 'output' => html_entity_decode($input, $flags, 'UTF-8')];
        }

        $utf8 = [];
        foreach (WebConformanceCases::utf8Inputs() as $hex) {
            $utf8[] = [
                'input_hex' => $hex,
                'output_hex' => bin2hex(mb_convert_encoding(hex2bin($hex), 'UTF-8', 'UTF-8')),
            ];
        }

        $tags = [];
        foreach (WebConformanceCases::stripTagsInputs() as $input) {
            $tags[] = ['input' => $input, 'output' => strip_tags($input)];
        }

        $floats = [];
        foreach (WebConformanceCases::floatInputs() as $value) {
            $number = (float) $value;
            $floats[] = ['value' => $value, 'string' => (string) $number, 'json' => json_encode($number, JSON_THROW_ON_ERROR)];
        }

        $json = [];
        foreach (WebConformanceCases::jsonInputs() as $name => [$value, $options]) {
            $json[] = [
                'name' => $name,
                'flags' => $options,
                // Preserve empty objects separately from empty PHP arrays in the recorded input.
                'value' => json_decode(json_encode($value, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION | JSON_THROW_ON_ERROR), false, flags: JSON_THROW_ON_ERROR),
                'output' => json_encode($value, $options, JSON_THROW_ON_ERROR),
            ];
        }

        $urls = [];
        foreach (WebConformanceCases::urlInputs() as $url) {
            $urls[] = [
                'url' => $url,
                'host' => strtolower((string) parse_url($url, PHP_URL_HOST)),
                'valid' => filter_var($url, FILTER_VALIDATE_URL) !== false,
            ];
        }

        $query = [];
        foreach (WebConformanceCases::queryInputs() as $name => $params) {
            $query[] = ['name' => $name, 'params' => $params, 'output' => http_build_query($params)];
        }

        $raw = [];
        foreach (WebConformanceCases::rawUrlInputs() as $input) {
            $raw[] = ['input' => $input, 'output' => rawurlencode($input)];
        }

        $casts = [];
        foreach (WebConformanceCases::castInputs() as $value) {
            $casts[] = [
                'value' => $value,
                'string' => is_scalar($value) ? (string) $value : null,
                'is_numeric' => is_numeric($value),
                'float' => is_numeric($value) ? (is_finite((float) $value) ? (float) $value : (is_nan((float) $value) ? 'NAN' : ((float) $value > 0 ? 'INF' : '-INF'))) : null,
            ];
        }

        $this->snapshot('compat', [
            'format' => self::FORMAT,
            'entities' => $entities,
            'utf8' => $utf8,
            'strip_tags' => $tags,
            'floats' => $floats,
            'json' => $json,
            'urls' => $urls,
            'query' => $query,
            'rawurlencode' => $raw,
            'casts' => $casts,
        ]);
    }

    /** Every HTML named reference decodes to the WHATWG value; nothing else does. */
    public function test_entity_table(): void
    {
        $file = base_path('tests/conformance/web/entities.json');
        $this->assertFileExists($file);
        $document = json_decode((string) file_get_contents($file), true, flags: JSON_THROW_ON_ERROR);

        $flags = ENT_QUOTES | ENT_HTML5;
        foreach ($document['entities'] as $name => $characters) {
            $this->assertSame($characters, html_entity_decode($name, $flags, 'UTF-8'), $name);
        }

        // The single-character entities PHP can encode must all be in the table.
        $table = get_html_translation_table(HTML_ENTITIES, $flags, 'UTF-8');
        foreach ($table as $characters => $name) {
            $this->assertSame($characters, $document['entities'][$name] ?? null, $name);
        }

        $this->assertSame(2125, count($document['entities']));
    }

    /** Run one adapter against its scripted responses and record what crossed the wire. */
    private function runProviderCase(string $name, array $case): array
    {
        $this->beginCase($case);

        $provider = match ([$case['provider'], $case['action']]) {
            ['tavily', 'search'], ['tavily', 'fetch'] => app(TavilyProvider::class),
            ['brave', 'search'] => app(BraveProvider::class),
            ['exa', 'search'], ['exa', 'fetch'] => app(ExaProvider::class),
            ['parallel', 'search'], ['parallel', 'fetch'] => app(ParallelProvider::class),
            ['perplexity', 'search'] => app(PerplexityProvider::class),
            ['jina', 'search'], ['jina', 'fetch'] => app(JinaProvider::class),
            ['firecrawl', 'search'], ['firecrawl', 'fetch'] => app(FirecrawlProvider::class),
            ['searxng', 'search'] => app(SearxngProvider::class),
            ['openai_native', 'search'] => app(OpenAiNativeSearchProvider::class),
            ['anthropic_native', 'search'] => app(AnthropicNativeSearchProvider::class),
            ['zai', 'search'] => app(ZaiMcpSearchProvider::class),
            ['zai', 'fetch'] => app(ZaiReaderFetchProvider::class),
            ['direct', 'fetch'] => app(DirectFetchProvider::class),
        };

        try {
            $response = $case['action'] === 'search'
                ? $provider->search(new WebSearchRequest(...$case['request']))
                : $provider->fetch(new WebFetchRequest(...$case['request']));

            $outcome = ['result' => $response->toArray(), 'error' => null];
        } catch (WebFetchPermanentException $exception) {
            $outcome = ['result' => null, 'error' => ['kind' => 'permanent', 'message' => $exception->getMessage()]];
        } catch (WebProviderException $exception) {
            $outcome = ['result' => null, 'error' => ['kind' => 'provider', 'message' => $exception->getMessage()]];
        } catch (Throwable $exception) {
            $outcome = ['result' => null, 'error' => ['kind' => 'unexpected', 'message' => $exception->getMessage()]];
        }

        $this->assertScriptedResponsesUsed($name);

        return [
            'name' => $name,
            'provider' => $case['provider'],
            'action' => $case['action'],
            'config' => (object) ($case['config'] ?? []),
            'guard' => (object) ($case['guard'] ?? []),
            'request' => (object) $case['request'],
            'responses' => array_map(self::publicResponse(...), $case['responses']),
            'requests' => $this->requests,
        ] + $outcome;
    }

    /** Run a manager call (repeated for cache hits) and record wire, cache and usage effects. */
    private function runManagerCase(string $name, array $case): array
    {
        $this->beginCase($case);

        $args = array_replace($case['request'], ['workspaceId' => $this->workspace->id]);
        $manager = $case['action'] === 'search' ? app(WebSearchProviderManager::class) : app(WebFetchProviderManager::class);

        $results = [];
        $error = null;

        for ($attempt = 0; $attempt < ($case['repeat'] ?? 1); $attempt++) {
            try {
                $results[] = $case['action'] === 'search'
                    ? $manager->search(new WebSearchRequest(...$args))->toArray()
                    : $manager->fetch(new WebFetchRequest(...$args))->toArray();
            } catch (WebFetchPermanentException $exception) {
                $error = ['kind' => 'permanent', 'message' => $exception->getMessage()];
                break;
            } catch (WebProviderException $exception) {
                $error = ['kind' => 'provider', 'message' => $exception->getMessage()];
                break;
            } catch (Throwable $exception) {
                $error = ['kind' => 'unexpected', 'message' => $exception->getMessage()];
                break;
            }
        }

        $this->assertScriptedResponsesUsed($name);

        return [
            'name' => $name,
            'action' => $case['action'],
            'config' => (object) ($case['config'] ?? []),
            'workspace_settings' => (object) ($case['workspace_settings'] ?? []),
            'request' => (object) $args,
            'repeat' => $case['repeat'] ?? 1,
            'responses' => array_map(self::publicResponse(...), $case['responses']),
            'requests' => $this->requests,
            'cache_ops' => $this->cacheOps,
            'usage_events' => $this->usageEvents(),
            'results' => $results,
            'error' => $error,
        ];
    }

    /** Run an agent tool call and record the exact string the model receives. */
    private function runToolCase(string $name, array $case): array
    {
        $this->beginCase($case);

        $agent = $this->toolAgent();
        $tool = $case['tool'] === 'web_search'
            ? new WebSearchTool($agent, app(WebSearchProviderManager::class), new WebToolFormatter)
            : new WebFetchTool($agent, app(WebFetchProviderManager::class), new WebToolFormatter, new MarkdownPageExtractor);

        $outputs = [];
        for ($attempt = 0; $attempt < ($case['repeat'] ?? 1); $attempt++) {
            $input = $case['input'];
            if ($attempt > 0 && isset($case['continuation'])) {
                $previous = json_decode(self::structuredData($outputs[0]), true, flags: JSON_THROW_ON_ERROR);
                $input = array_replace($input, $case['continuation'], ['chunk_token' => $previous['next_chunk_token'] ?? '']);
            }

            $outputs[] = $tool->handle(new ToolRequest($input));
        }

        $this->assertScriptedResponsesUsed($name);

        return [
            'name' => $name,
            'tool' => $case['tool'],
            'config' => (object) ($case['config'] ?? []),
            'workspace_settings' => (object) ($case['workspace_settings'] ?? []),
            'input' => (object) $case['input'],
            'responses' => array_map(self::publicResponse(...), $case['responses']),
            'repeat' => $case['repeat'] ?? 1,
            'requests' => $this->requests,
            'outputs' => $outputs,
            'usage_events' => $this->usageEvents(),
        ];
    }

    /** Reset every per-case input: config, storage, cache, guard and scripted HTTP. */
    private function beginCase(array $case): void
    {
        $this->requests = [];
        $this->cacheOps = [];
        $this->cacheStore = [];
        $this->scripted = $case['responses'];

        IntegrationSetting::query()->delete();
        WebUsageEvent::query()->delete();
        AppSetting::query()->delete();
        config(['web' => WebConformanceCases::baseConfig()]);
        config($case['config'] ?? []);

        foreach ($case['workspace_settings'] ?? [] as $key => $value) {
            AppSetting::setValue($key, $value, 'web');
        }

        $guard = $case['guard'] ?? [];
        $this->app->instance(WebRequestGuard::class, new WebFixtureWebRequestGuard($guard['host_ips'] ?? [], $guard['allowed_private_hosts'] ?? []));
    }

    /** The first unused scripted response whose URL pattern matches the request. */
    private function respond(Request $request): PromiseInterface
    {
        foreach ($this->scripted as $index => $scripted) {
            $used = ($scripted['used'] ?? false) && ! ($scripted['repeatable'] ?? false);

            if ($used || ! Str::is($scripted['url'], $request->url())) {
                continue;
            }

            $this->scripted[$index]['used'] = true;
            $this->requests[] = self::describeRequest($request);

            return Http::response(
                array_key_exists('body_base64', $scripted) ? base64_decode($scripted['body_base64'], true) : (array_key_exists('asset', $scripted) ? WebConformanceCases::assets()[$scripted['asset']] : $scripted['body']),
                $scripted['status'] ?? 200,
                $scripted['headers'] ?? [],
            );
        }

        throw new RuntimeException('No scripted response for '.$request->method().' '.$request->url());
    }

    private function assertScriptedResponsesUsed(string $name): void
    {
        foreach ($this->scripted as $index => $scripted) {
            $this->assertTrue($scripted['used'] ?? false, "{$name}: scripted response {$index} ({$scripted['url']}) was never requested; requests sent: ".json_encode(array_column($this->requests, 'url')));
        }
    }

    /** Usage rows written since the case began, in insertion order, without storage metadata. */
    private function usageEvents(): array
    {
        return WebUsageEvent::query()
            ->orderBy('id')
            ->get()
            ->map(fn (WebUsageEvent $event): array => array_diff_key($event->toArray(), array_flip(['id', 'occurred_at', 'created_at', 'updated_at'])))
            ->all();
    }

    private function toolAgent(): User
    {
        $agent = new User;
        $agent->forceFill(['id' => 'agent-1', 'workspace_id' => $this->workspace->id]);

        return $agent;
    }

    private function context(): array
    {
        return [
            'workspace_id' => $this->workspace->id,
            'agent_id' => 'agent-1',
            'now' => self::NOW,
            'guard_default_ip' => self::PUBLIC_IP,
        ];
    }

    /** The request as the application built it; library-added headers are not part of the contract. */
    private static function describeRequest(Request $request): array
    {
        $headers = [];

        foreach ($request->headers() as $name => $values) {
            $name = strtolower($name);

            if (in_array($name, ['host', 'content-length'], true) || ($name === 'user-agent' && ($values[0] ?? '') === 'GuzzleHttp/7')) {
                continue;
            }

            $headers[$name] = implode(', ', array_map(fn ($value): string => (string) $value, $values));
        }

        ksort($headers);

        return [
            'method' => $request->method(),
            'url' => $request->url(),
            'headers' => (object) $headers,
            'body' => (string) $request->body(),
        ];
    }

    private static function publicResponse(array $scripted): array
    {
        unset($scripted['used'], $scripted['repeatable']);

        return $scripted;
    }

    /** The `Structured data:` JSON object at the end of a tool output. */
    private static function structuredData(string $output): string
    {
        $marker = "Structured data:\n";
        $position = strrpos($output, $marker);

        if ($position === false) {
            throw new RuntimeException('Tool output has no structured data: '.$output);
        }

        return substr($output, $position + strlen($marker));
    }

    /** Verify exact generated bytes and report the first divergent fixture as a PHPUnit diff. */
    private function snapshot(string $name, array $document): void
    {
        $file = base_path("tests/conformance/web/{$name}.json");
        $body = json_encode($document, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n";

        if (getenv('RECORD_WEB') === '1') {
            $this->assertSame(strlen($body), file_put_contents($file, $body), $name);

            return;
        }

        $this->assertFileExists($file);
        $this->assertSame(file_get_contents($file), $body, $name);
    }
}

/** Fixed answers to DNS so the SSRF guard runs without a resolver. */
final class WebFixtureWebRequestGuard extends WebRequestGuard
{
    /**
     * @param  array<string, list<string>>  $records
     * @param  list<string>  $allowedPrivateHosts
     */
    public function __construct(private readonly array $records = [], array $allowedPrivateHosts = [])
    {
        parent::__construct($allowedPrivateHosts);
    }

    protected function resolveIpAddresses(string $host): array
    {
        return $this->records[$host] ?? [WebConformanceTest::PUBLIC_IP];
    }
}

/**
 * Inputs of every web vector. The outputs live in tests/conformance/web and are
 * only rewritten in record mode. Response bodies follow the providers' public
 * documentation, with the extra fields adapters are expected to ignore.
 */
final class WebConformanceCases
{
    public const USER_AGENT = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36';

    /** A gzip stream of "plain body from gzip". */
    public const GZIP_BODY = 'H4sIAAAAAAAAAyvISczMU0jKT6lUSCvKz1VIr8osAAChPDy3FAAAAA==';

    /** A raw deflate stream of "zlib body from deflate". */
    public const DEFLATE_BODY = 'q8rJTFJIyk+pVEgrys9VSElNy0ksSQUA';

    /** A zlib stream of "zlib body from deflate". */
    public const ZLIB_BODY = 'eJyryslMUkjKT6lUSCvKz1VISU3LSSxJBQBexQhJ';

    /** A gzip stream of an HTML page titled "Gzipped page". */
    public const GZIP_HTML = 'H4sIAAAAAAAAAzWNQQ6AIAwEv8ILbLg3vfoBP4DSSBOQBoiJvl4C8bq7M4uhpUgY2HnCJi0yra+osjfqTkaYGcJc7Nk/hMnJ1Rn7T3trCZW2IHVgxpUid3ccOWnhWtkvCNo1E4XpgXH+ATC22SmDAAAA';

    /** config/web.php with every environment override unset. */
    public static function baseConfig(): array
    {
        return [
            'cache' => [
                'enabled' => true,
                'ttl_seconds' => 900,
            ],
            'search' => [
                'default_provider' => 'tavily',
                'fallback_providers' => [],
                'max_results' => 8,
                'timeout_seconds' => 30,
                'output_limit_chars' => 60000,
            ],
            'fetch' => [
                'default_provider' => 'direct',
                'fallback_providers' => ['jina'],
                'allow_external' => false,
                'allowed_private_hosts' => [],
                'timeout_seconds' => 30,
                'max_bytes' => 10485760,
                'max_chars' => 12000,
                'output_limit_chars' => 100000,
                'user_agent' => self::USER_AGENT,
            ],
            'policy' => [
                'allowed_domains' => [],
                'blocked_domains' => [],
            ],
            'providers' => [
                'direct' => [
                    'label' => 'Direct Fetch',
                    'capabilities' => ['fetch'],
                    'enabled' => true,
                    'integration_id' => null,
                ],
                'tavily' => [
                    'label' => 'Tavily',
                    'capabilities' => ['search', 'fetch', 'crawl'],
                    'enabled' => true,
                    'integration_id' => 'web.tavily',
                    'api_key_env' => 'TAVILY_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.tavily.com',
                    'api_key_url' => 'https://app.tavily.com/home',
                ],
                'zai' => [
                    'label' => 'Z.AI',
                    'capabilities' => ['search', 'fetch'],
                    'enabled' => true,
                    'integration_id' => 'web.zai',
                    'api_key_env' => 'ZAI_API_KEY',
                    'api_key' => null,
                    'remote_url' => 'https://api.z.ai/api/mcp/web_search_prime/mcp',
                    'base_url' => 'https://api.z.ai/api/coding/paas/v4',
                    'chat_model' => 'glm-5.1',
                    'api_key_url' => 'https://api.z.ai/',
                ],
                'firecrawl' => [
                    'label' => 'Firecrawl',
                    'capabilities' => ['search', 'fetch', 'crawl'],
                    'enabled' => true,
                    'integration_id' => 'web.firecrawl',
                    'api_key_env' => 'FIRECRAWL_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.firecrawl.dev',
                    'api_key_url' => 'https://www.firecrawl.dev/app/api-keys',
                ],
                'exa' => [
                    'label' => 'Exa',
                    'capabilities' => ['search', 'fetch'],
                    'enabled' => true,
                    'integration_id' => 'web.exa',
                    'api_key_env' => 'EXA_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.exa.ai',
                    'api_key_url' => 'https://dashboard.exa.ai/api-keys',
                ],
                'brave' => [
                    'label' => 'Brave Search',
                    'capabilities' => ['search'],
                    'enabled' => true,
                    'integration_id' => 'web.brave',
                    'api_key_env' => 'BRAVE_SEARCH_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.search.brave.com',
                    'api_key_url' => 'https://api.search.brave.com/app/keys',
                ],
                'parallel' => [
                    'label' => 'Parallel',
                    'capabilities' => ['search', 'fetch'],
                    'enabled' => true,
                    'integration_id' => 'web.parallel',
                    'api_key_env' => 'PARALLEL_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.parallel.ai',
                ],
                'jina' => [
                    'label' => 'Jina Reader',
                    'capabilities' => ['search', 'fetch'],
                    'enabled' => true,
                    'integration_id' => 'web.jina',
                    'api_key_env' => 'JINA_API_KEY',
                    'api_key' => null,
                    'search_url' => 'https://s.jina.ai',
                    'reader_url' => 'https://r.jina.ai',
                    'api_key_url' => 'https://jina.ai/reader',
                ],
                'searxng' => [
                    'label' => 'SearXNG',
                    'capabilities' => ['search'],
                    'enabled' => false,
                    'integration_id' => 'web.searxng',
                    'base_url' => null,
                ],
                'perplexity' => [
                    'label' => 'Perplexity Search',
                    'capabilities' => ['search'],
                    'enabled' => true,
                    'integration_id' => 'web.perplexity',
                    'api_key_env' => 'PERPLEXITY_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.perplexity.ai',
                    'api_key_url' => 'https://www.perplexity.ai/settings/api',
                ],
                'openai_native' => [
                    'label' => 'OpenAI Native Web Search',
                    'capabilities' => ['search'],
                    'enabled' => true,
                    'integration_id' => 'web.openai_native',
                    'api_key_env' => 'OPENAI_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.openai.com/v1',
                    'model' => 'gpt-5',
                ],
                'anthropic_native' => [
                    'label' => 'Anthropic Native Web Search',
                    'capabilities' => ['search'],
                    'enabled' => true,
                    'integration_id' => 'web.anthropic_native',
                    'api_key_env' => 'ANTHROPIC_API_KEY',
                    'api_key' => null,
                    'base_url' => 'https://api.anthropic.com',
                    'model' => 'claude-sonnet-4-20250514',
                    'max_uses' => 5,
                ],
            ],
        ];
    }

    /** One API key per credentialed provider. */
    public static function providerKeys(): array
    {
        return [
            'web.providers.tavily.api_key' => 'tavily-key',
            'web.providers.brave.api_key' => 'brave-key',
            'web.providers.exa.api_key' => 'exa-key',
            'web.providers.firecrawl.api_key' => 'firecrawl-key',
            'web.providers.parallel.api_key' => 'parallel-key',
            'web.providers.perplexity.api_key' => 'perplexity-key',
            'web.providers.openai_native.api_key' => 'openai-key',
            'web.providers.anthropic_native.api_key' => 'anthropic-key',
            'web.providers.zai.api_key' => 'zai-key',
        ];
    }

    /** A scripted response. */
    public static function response(string $url, string $body, int $status = 200, array $headers = []): array
    {
        return ['url' => $url, 'status' => $status, 'headers' => $headers, 'body' => $body];
    }

    /** A JSON response. */
    public static function jsonResponse(string $url, string $body, int $status = 200): array
    {
        return self::response($url, $body, $status, ['Content-Type' => 'application/json']);
    }

    /** Request building and response parsing of every adapter, success and failure. */
    public static function providerCases(): array
    {
        return array_merge(
            self::apiProviderCases(),
            self::textProviderCases(),
            self::nativeSearchProviderCases(),
            self::zaiProviderCases(),
            self::directFetchCases(),
        );
    }

    /** JSON in, JSON out adapters: Tavily, Brave, Exa, Parallel and Perplexity. */
    private static function apiProviderCases(): array
    {
        $keys = self::providerKeys();

        return [
            // Tavily -------------------------------------------------------------------
            'tavily search basic' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'who is Leo Messi?'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
                    {"query":"Who is Leo Messi?","answer":"Lionel Messi, born in 1987, is an Argentine footballer widely regarded as one of the greatest players of his generation.","images":[],"results":[{"title":"Lionel Messi Facts | Britannica","url":"https://www.britannica.com/facts/Lionel-Messi","content":"Lionel Messi, an Argentine footballer, is widely regarded as one of the greatest football players of his generation.","score":0.81025416,"raw_content":null,"published_date":"Tue, 11 Mar 2025 17:00:00 GMT","favicon":"https://britannica.com/favicon.png","images":[{"url":"<string>","description":"<string>"}],"id":"a3f9c2-04"},{"title":"Messi - ESPN","url":"https://www.espn.com/soccer/player/_/id/45843/lionel-messi","content":null,"score":1.0,"raw_content":"Full page text that was not requested.","id":"b7d1e0-11"}],"response_time":"1.67","auto_parameters":{"topic":"general","search_depth":"basic"},"usage":{"credits":1},"request_id":"123e4567-e89b-12d3-a456-426614174111"}
                    JSON)],
            ],
            'tavily search advanced with domains and answer' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust async "await" + futures/generators & pinning', 'maxResults' => 25, 'allowedDomains' => ['https://Rust-Lang.org/', 'docs.rs'], 'blockedDomains' => ['github.com', 'github.com', ''], 'searchDepth' => 'advanced', 'includeAnswer' => true, 'mode' => 'deep', 'recency' => 'news', 'country' => 'us', 'timeoutSeconds' => 12],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
                    {"query":"rust async \"await\" + futures/generators & pinning","answer":"Rust's async/await syntax lets asynchronous code be written as if it were synchronous.","results":[{"title":"Asynchronous Programming in Rust","url":"https://rust-lang.github.io/async-book/","content":"The Rust Async Book.","score":"0.62","published_date":"Mon, 02 Jun 2025 09:00:00 GMT","raw_content":false}],"response_time":2.5,"request_id":"req-2"}
                    JSON)],
            ],
            'tavily search without snippets' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'no snippets', 'includeSnippets' => false, 'maxResults' => 0, 'searchDepth' => 'weird', 'mode' => 'unknown'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
                    {"results":[{"title":"A","url":"https://example.com/a","content":"Snippet A","score":0.3},{"title":42,"url":"https://example.com/b","content":"Snippet B","published_date":""}],"answer":null,"response_time":0.2}
                    JSON)],
            ],
            'tavily search long answer is limited' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'long answer', 'includeAnswer' => true, 'outputLimitChars' => 1200],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', json_encode(['answer' => str_repeat('Answer sentence. ', 60), 'results' => []]))],
            ],
            'tavily search mixed result items' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'mixed items'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
                    {"results":[{"title":"Ok","url":"https://example.com/ok"},"text",{"url":42,"title":true},{"title":"No url","content":"x"},{"title":"Numeric score","url":"https://example.com/score","score":"1e-1"},{"title":"Bad score","url":"https://example.com/bad","score":"high"}],"answer":42}
                    JSON)],
            ],
            'tavily search base url override' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys + ['web.providers.tavily.base_url' => 'https://proxy.example/tavily/'],
                'request' => ['query' => 'proxy', 'maxResults' => 3],
                'responses' => [self::jsonResponse('https://proxy.example/tavily/search', '{"results":[]}')],
            ],
            'tavily search http 500' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', '{"detail":{"error":"provider down"}}', 500)],
            ],
            'tavily search http 429 body is kept' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'limited'],
                'responses' => [self::response('https://api.tavily.com/search', str_repeat('k', 1500), 429, ['Content-Type' => 'text/plain'])],
            ],
            'tavily search invalid json' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'bad json'],
                'responses' => [self::response('https://api.tavily.com/search', '<html>Bad gateway</html>', 200, ['Content-Type' => 'text/html'])],
            ],
            'tavily search scalar json' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'scalar'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', '"just a string"')],
            ],
            'tavily search malformed success' => [
                'provider' => 'tavily', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'malformed'],
                'responses' => [self::jsonResponse('https://api.tavily.com/search', '{"unexpected":"shape","results":"not-a-list"}')],
            ],
            'tavily search missing key' => [
                'provider' => 'tavily', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
            'tavily fetch markdown' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/article'],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', <<<'JSON'
                    {"results":[{"url":"https://example.com/article","title":"Example Article","raw_content":"# Example Article\n\nIntro paragraph.\n\n## Details\n\n- one\n- two\n","images":[]}],"failed_results":[],"response_time":0.5,"request_id":"123e4567-e89b-12d3-a456-426614174111"}
                    JSON)],
            ],
            'tavily fetch html format' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page', 'format' => 'html', 'timeoutSeconds' => 9],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', <<<'JSON'
                    {"results":[{"url":"https://example.com/page","title":"Page","content":"<main><h1>Page</h1></main>"}],"failed_results":[{"url":"https://example.com/other","error":"Failed to retrieve content"}]}
                    JSON)],
            ],
            'tavily fetch failed results' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/unavailable'],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', <<<'JSON'
                    {"results":[],"failed_results":[{"url":"https://example.com/unavailable","error":"Failed to retrieve content"}],"response_time":0.1,"request_id":"req-3"}
                    JSON)],
            ],
            'tavily fetch content is limited' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/long', 'outputLimitChars' => 1200],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', json_encode(['results' => [['url' => 'https://example.com/long', 'raw_content' => str_repeat('Paragraph of text. ', 100)]]]))],
            ],
            'tavily fetch http 500' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', '{"detail":{"error":"provider down"}}', 500)],
            ],
            'tavily fetch missing key' => [
                'provider' => 'tavily', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [],
            ],
            'tavily fetch private target is not sent' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://intranet.example/page'],
                'guard' => ['host_ips' => ['intranet.example' => ['10.0.0.5']]],
                'responses' => [],
            ],
            'tavily fetch unresolved target is not sent' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://nx.example/page'],
                'guard' => ['host_ips' => ['nx.example' => []]],
                'responses' => [],
            ],
            'tavily fetch target with credentials is not sent' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://user:secret@example.com/page'],
                'responses' => [],
            ],
            'tavily fetch ftp target is not sent' => [
                'provider' => 'tavily', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'ftp://example.com/file'],
                'responses' => [],
            ],

            // Brave ----------------------------------------------------------------------
            'brave search basic' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust "async" + runtime/threads & more', 'maxResults' => 5, 'country' => 'DE', 'language' => 'de', 'recency' => 'pw'],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', <<<'JSON'
                    {"query":{"original":"rust \"async\" + runtime/threads & more","altered":"rust async runtime threads more","spellcheck_off":false,"more_results_available":true},"web":{"type":"search","results":[{"title":"Tokio — An asynchronous runtime for Rust","url":"https://tokio.rs/","source":"https://tokio.rs","description":"Tokio is an asynchronous <strong>runtime</strong> for Rust. It provides the building blocks needed for writing network applications.","age":"March 3, 2025","page_age":"2025-03-03T00:00:00","page_fetched":true,"extra_snippets":["First additional excerpt from the page..."],"family_friendly":true,"type":"search_result"},{"title":"Asynchronous Programming in Rust","url":"https://rust-lang.github.io/async-book/01_getting_started/01_chapter.html","description":"Rust provides an async/await mechanism.\nLearn more &laquo;here&raquo;.","age":null,"page_age":null,"family_friendly":true,"type":"search_result"}],"family_friendly":true},"summarizer":{"type":"summarizer","status":"unavailable"},"mixed":{"type":"mixed","main":[{"type":"web","index":0,"all":false}]},"faq":{},"news":{},"discussions":{},"videos":{},"locations":{},"infobox":{}}
                    JSON)],
            ],
            'brave search unicode query' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => "nachhaltige Energie – 経済 ~ 100% 'ok'", 'maxResults' => 99],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', '{"query":{"original":"x"},"web":{"results":[]}}')],
            ],
            'brave search without snippets' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'no snippets', 'includeSnippets' => false],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', '{"web":{"results":[{"url":"https://example.com/only-url","description":"never shown"}]}}')],
            ],
            'brave search empty response' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'nothing'],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', '{}')],
            ],
            'brave search http 429' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'limited'],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', '{"message":"Too Many Requests","code":429}', 429)],
            ],
            'brave search missing key' => [
                'provider' => 'brave', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
            'brave search request overrides' => [
                'provider' => 'brave', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x', 'provider' => 'Brave-Search', 'maxResults' => 1, 'country' => '', 'language' => '  '],
                'responses' => [self::jsonResponse('https://api.search.brave.com/res/v1/web/search*', '{"web":{"results":[]}}')],
            ],

            // Exa ------------------------------------------------------------------------
            'exa search neural' => [
                'provider' => 'exa', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust async runtime comparison'],
                'responses' => [self::jsonResponse('https://api.exa.ai/search', <<<'JSON'
                    {"requestId":"d9c8b7a6-5f4e-4d3c-9b2a-1c0d9e8f7a6b","resolvedSearchType":"neural","results":[{"title":"Asynchronous Programming in Rust","url":"https://rust-lang.github.io/async-book/","publishedDate":"2024-06-01T00:00:00.000Z","author":"The Rust Async Book Working Group","score":0.8723145,"id":"https://rust-lang.github.io/async-book/","text":"Rust's async/await syntax makes asynchronous code look synchronous.","highlights":["Rust provides an async/await syntax."],"summary":null,"image":null},{"title":"Tokio Tutorial","url":"https://tokio.rs/tokio/tutorial","publishedDate":"2023-11-12T19:00:00.000Z","score":0.75,"text":"Tokio is an asynchronous runtime for Rust."}],"costDollars":{"total":0.005,"search":{"neural":0.0025,"keyword":0.0},"contents":{"text":0.001,"highlights":0.0,"summary":0.0}},"searchTime":0.412,"decisions":{"answers":{}},"warnings":[],"notices":[]}
                    JSON)],
            ],
            'exa search fast mode without snippets' => [
                'provider' => 'exa', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'fast', 'mode' => 'fast', 'includeSnippets' => false, 'maxResults' => 50, 'timeoutSeconds' => 200],
                'responses' => [self::jsonResponse('https://api.exa.ai/search', '{"requestId":"r2","results":[{"title":"Only a title","url":"https://example.com/only-title","text":"hidden","publishedDate":"","score":null}]}')],
            ],
            'exa search basic mode maps to auto' => [
                'provider' => 'exa', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'basic', 'mode' => 'basic'],
                'responses' => [self::jsonResponse('https://api.exa.ai/search', '{"results":[{"url":"https://example.com/x"}]}')],
            ],
            'exa search http 500' => [
                'provider' => 'exa', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.exa.ai/search', '{"requestId":"r3","error":"Internal error","tag":"INTERNAL_ERROR"}', 500)],
            ],
            'exa search missing key' => [
                'provider' => 'exa', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
            'exa fetch contents' => [
                'provider' => 'exa', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/article'],
                'responses' => [self::jsonResponse('https://api.exa.ai/contents', <<<'JSON'
                    {"statuses":[{"id":"https://example.com/article","status":"success","source":"live","error":null}],"results":[{"title":"Example Article","url":"https://example.com/article","id":"https://example.com/article","text":"Example article body.\n\nSecond paragraph.","publishedDate":"2025-01-10T08:00:00.000Z","author":"Ada","image":"https://example.com/og.png","excerpt":"Example article body.","score":null,"livecrawl":"fallback"}],"costDollars":{"total":0.001,"contents":{"text":0.001,"highlights":0.0,"summary":0.0}},"searchTime":0.0,"context":null}
                    JSON)],
            ],
            'exa fetch failed status' => [
                'provider' => 'exa', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/missing'],
                'responses' => [self::jsonResponse('https://api.exa.ai/contents', '{"statuses":[{"id":"https://example.com/missing","status":"failed","source":"none","error":{"tag":"HTTP_ERROR","httpStatusCode":404}}],"results":[],"costDollars":{"total":0.0},"searchTime":0.0}')],
            ],
            'exa fetch custom limit' => [
                'provider' => 'exa', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/long', 'outputLimitChars' => 1500],
                'responses' => [self::jsonResponse('https://api.exa.ai/contents', json_encode(['results' => [['title' => 'Long', 'url' => 'https://example.com/long', 'text' => str_repeat('Exa text. ', 200)]]]))],
            ],
            'exa fetch http 500' => [
                'provider' => 'exa', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.exa.ai/contents', '{"error":"provider down"}', 500)],
            ],
            'exa fetch missing key' => [
                'provider' => 'exa', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [],
            ],

            // Parallel -------------------------------------------------------------------
            'parallel search base processor' => [
                'provider' => 'parallel', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'Parallel Web Systems announcements'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/search', <<<'JSON'
                    {"search_id":"search_fcb2b4f3c75e418687bccaa1a8381331","results":[{"url":"https://www.example.com","title":"Sample webpage title","publish_date":"2024-01-15","excerpts":["Sample excerpt 1","Sample excerpt 2"],"domain":"www.example.com","index":0,"score":1.5},{"url":"https://example.org/docs","title":"Docs","description":"Legacy description field","snippet":"Legacy snippet field","publish_date":null,"index":1}],"session_id":"session_fcb2b4f3c75e418687bccaa1a8381331"}
                    JSON)],
            ],
            'parallel search deep mode' => [
                'provider' => 'parallel', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'deep', 'mode' => 'deep', 'maxResults' => 50, 'includeSnippets' => false],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/search', '{"results":[{"url":"https://example.com/a","title":"A","snippet":"hidden"}]}')],
            ],
            'parallel search legacy web results' => [
                'provider' => 'parallel', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'legacy'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/search', '{"web":[{"title":"From web","url":"https://example.com/from-web"}]}')],
            ],
            'parallel search http 500' => [
                'provider' => 'parallel', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/search', '{"type":"error","error":{"ref_id":"search_x","message":"Internal"}}', 500)],
            ],
            'parallel search missing key' => [
                'provider' => 'parallel', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
            'parallel extract content' => [
                'provider' => 'parallel', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/extract', <<<'JSON'
                    {"extract_id":"extract_8a911eb27c7a4afaa20d0d9dc98d07c0","results":[{"url":"https://example.com/page","title":"Example Title","content":"# Example Title\n\nExtracted content.\n","excerpts":["Extracted content."],"full_content":"# Example Title\n\nExtracted content.\n","links":["https://www.example.com/about"]}],"errors":[],"session_id":"session_8a911eb27c7a4afaa20d0d9dc98d07c0","processing_time_ms":120.5}
                    JSON)],
            ],
            'parallel extract text and markdown fallbacks' => [
                'provider' => 'parallel', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/text'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/extract', '{"results":[{"url":"https://example.com/text","text":"Plain text fallback."}]}')],
            ],
            'parallel extract whole payload fallback' => [
                'provider' => 'parallel', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/whole'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/extract', '{"url":"https://example.com/whole","title":"Whole","markdown":"**Markdown** from the whole payload."}')],
            ],
            'parallel extract http 500' => [
                'provider' => 'parallel', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.parallel.ai/v1beta/extract', '{"error":"provider down"}', 500)],
            ],
            'parallel extract missing key' => [
                'provider' => 'parallel', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [],
            ],

            // Perplexity -----------------------------------------------------------------
            'perplexity search basic' => [
                'provider' => 'perplexity', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => "What's new in Python 3.15?"],
                'responses' => [self::jsonResponse('https://api.perplexity.ai/search', <<<'JSON'
                    {"id":"f5b2dc0f-0b81-4a70-b8b0-10be52b8ce08","results":[{"last_updated":"2026-11-19","snippet":"# What’s new in Python 3.15 ¶\n\nThis article explains the new features in Python 3.15.","title":"What’s new in Python 3.15","url":"https://docs.python.org/3//whatsnew/3.15.html"},{"date":"2026-06-10","last_updated":"2026-11-18","snippet":"Download the latest versions of Python.","title":"Download Python","url":"https://www.python.org/downloads/"}]}
                    JSON)],
            ],
            'perplexity search language recency and blocked domains' => [
                'provider' => 'perplexity', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x', 'language' => 'en', 'recency' => 'month', 'blockedDomains' => ['https://Reddit.com/r/rust', 'news.ycombinator.com'], 'country' => 'gb', 'maxResults' => 3],
                'responses' => [self::jsonResponse('https://api.perplexity.ai/search', '{"id":"p2","results":[{"title":"t","url":"https://example.com/t","snippet":"s","last_updated":null,"date":null}]}')],
            ],
            'perplexity search allowed domains win over blocked' => [
                'provider' => 'perplexity', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x', 'allowedDomains' => ['example.com'], 'blockedDomains' => ['example.org'], 'includeSnippets' => false],
                'responses' => [self::jsonResponse('https://api.perplexity.ai/search', '{"results":[{"title":"t","url":"https://example.com/t","snippet":"s","last_updated":"2026-01-01T00:00:00.000Z"}]}')],
            ],
            'perplexity search http 500' => [
                'provider' => 'perplexity', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.perplexity.ai/search', '{"error":{"type":"server_error","message":"provider down"}}', 500)],
            ],
            'perplexity search missing key' => [
                'provider' => 'perplexity', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
        ];
    }

    /** Adapters that read markdown or text: Jina, Firecrawl and SearXNG. */
    private static function textProviderCases(): array
    {
        $keys = self::providerKeys();
        $searxng = $keys + ['web.providers.searxng.base_url' => 'https://search.test'];
        $jina = ['web.providers.jina.api_key' => 'jina-key'];

        return [
            // Jina ------------------------------------------------------------------------
            'jina search links from markdown' => [
                'provider' => 'jina', 'action' => 'search', 'config' => $jina,
                'request' => ['query' => 'rust async runtime / tokio vs smol', 'maxResults' => 2],
                'responses' => [self::response('https://s.jina.ai/*', <<<'MD'
                    Title: rust async runtime / tokio vs smol
                    URL Source: https://jina.ai/reader/
                    Markdown Content:

                    [Tokio - An asynchronous runtime for Rust](https://tokio.rs/)  The leading async runtime.
                    [smol - a small and fast async runtime](https://github.com/smol-rs/smol)
                    [Async book: Getting Started](https://rust-lang.github.io/async-book/01_getting_started/01_chapter.html)
                    Not a link: [broken](ftp://example.com/x) and [empty]() and [text](https://
                    MD, 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina search without key sends no authorization' => [
                'provider' => 'jina', 'action' => 'search',
                'request' => ['query' => 'a b', 'maxResults' => 8, 'includeSnippets' => false],
                'responses' => [self::response('https://s.jina.ai/*', "[One](https://example.com/1)\n[Two](https://example.com/2)", 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina search without links falls back to the text' => [
                'provider' => 'jina', 'action' => 'search', 'config' => $jina,
                'request' => ['query' => 'no links here', 'outputLimitChars' => 1000],
                'responses' => [self::response('https://s.jina.ai/*', "It's 10:35 in Amsterdam.\nNo sources found.".str_repeat(' Padding words.', 200), 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina search http 503' => [
                'provider' => 'jina', 'action' => 'search', 'config' => $jina,
                'request' => ['query' => 'busy'],
                'responses' => [self::response('https://s.jina.ai/*', '{"code":451,"name":"RateLimitError","readable":"Unauthenticated Client Rate Limit Exceeded"}', 503, ['Content-Type' => 'application/json'])],
            ],
            'jina search base url override' => [
                'provider' => 'jina', 'action' => 'search', 'config' => $jina + ['web.providers.jina.search_url' => 'https://search-proxy.example/'],
                'request' => ['query' => 'q'],
                'responses' => [self::response('https://search-proxy.example/q', 'nothing', 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina fetch reader' => [
                'provider' => 'jina', 'action' => 'fetch', 'config' => $jina,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://r.jina.ai/*', <<<'MD'
                    Title: Example Page
                    URL Source: https://example.com/page
                    Published Time: 2026-01-02T10:00:00+00:00
                    Markdown Content:
                    Example Page
                    ============

                    A reader paragraph with a [link](https://example.com/other).

                    ## Section

                    More text.
                    MD, 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina fetch http url' => [
                'provider' => 'jina', 'action' => 'fetch', 'config' => $jina,
                'request' => ['url' => 'http://example.com/page', 'outputLimitChars' => 1000],
                'responses' => [self::response('https://r.jina.ai/*', "Reader body.\n".str_repeat('Line of text. ', 150), 200, ['Content-Type' => 'text/plain'])],
            ],
            'jina fetch http 500' => [
                'provider' => 'jina', 'action' => 'fetch', 'config' => $jina,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://r.jina.ai/*', 'upstream error', 500, ['Content-Type' => 'text/plain'])],
            ],
            'jina fetch private target is not sent' => [
                'provider' => 'jina', 'action' => 'fetch', 'config' => $jina,
                'request' => ['url' => 'http://localhost/page'],
                'responses' => [],
            ],

            // Firecrawl --------------------------------------------------------------------
            'firecrawl search list payload' => [
                'provider' => 'firecrawl', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust async runtime'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/search', <<<'JSON'
                    {"success":true,"data":[{"title":"Tokio","url":"https://tokio.rs/","description":"Tokio is an asynchronous runtime for Rust.","markdown":null},{"title":"Async Book","url":"https://rust-lang.github.io/async-book/","description":null,"markdown":"# Async Book\n\nContent."}]}
                    JSON)],
            ],
            'firecrawl search results key' => [
                'provider' => 'firecrawl', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x', 'maxResults' => 30, 'includeSnippets' => false],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/search', '{"success":true,"results":[{"title":"A","url":"https://example.com/a","description":"hidden"}],"warning":"No web results found"}')],
            ],
            'firecrawl search documented nested data' => [
                'provider' => 'firecrawl', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'nested'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/search', <<<'JSON'
                    {"success":true,"data":{"web":[{"title":"Example","description":"Description from search result","url":"https://example.com/","markdown":null,"html":null,"rawHtml":null,"links":[],"metadata":{"url":"https://example.com/","title":"Example","statusCode":200}}]},"creditsUsed":1}
                    JSON)],
            ],
            'firecrawl search http 500' => [
                'provider' => 'firecrawl', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/search', '{"success":false,"error":"Internal server error","code":"INTERNAL_SERVER_ERROR"}', 500)],
            ],
            'firecrawl search missing key' => [
                'provider' => 'firecrawl', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
            'firecrawl scrape markdown' => [
                'provider' => 'firecrawl', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/article'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/scrape', <<<'JSON'
                    {"success":true,"data":{"markdown":"# Example Article\n\nBody of the article.\n","metadata":{"title":"Example Article","description":"An example.","language":"en","sourceURL":"https://example.com/canonical-article","statusCode":200,"contentType":"text/html"},"html":"<html><body>…</body></html>","rawHtml":"<html><body>…</body></html>","links":[],"images":[],"usesCache":false},"scrapeId":"sc-1","creditsUsed":1}
                    JSON)],
            ],
            'firecrawl scrape html format' => [
                'provider' => 'firecrawl', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page', 'format' => 'html'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/scrape', <<<'JSON'
                    {"success":true,"data":{"html":"<main><h1>Page</h1></main>","metadata":{"sourceURL":"https://example.com/page","title":"Page"}}}
                    JSON)],
            ],
            'firecrawl scrape content fallback' => [
                'provider' => 'firecrawl', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/legacy'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/scrape', '{"content":"Legacy content field","title":"Ignored"}')],
            ],
            'firecrawl scrape http 500' => [
                'provider' => 'firecrawl', 'action' => 'fetch', 'config' => $keys,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.firecrawl.dev/v1/scrape', '{"success":false,"error":"provider down","code":"BAD_REQUEST"}', 500)],
            ],
            'firecrawl scrape missing key' => [
                'provider' => 'firecrawl', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [],
            ],

            // SearXNG ---------------------------------------------------------------------
            'searxng search' => [
                'provider' => 'searxng', 'action' => 'search', 'config' => $searxng,
                'request' => ['query' => 'rust async & "await" / threads', 'maxResults' => 2],
                'responses' => [self::jsonResponse('https://search.test/search*', <<<'JSON'
                    {"results":[{"url":"https://tokio.rs/","title":"Tokio","content":"Tokio is an asynchronous runtime for Rust.","engine":"duckduckgo","score":1.75,"category":"general","engines":["duckduckgo","brave"],"parsed_url":["https","tokio.rs","/","","",""],"positions":[1,2]},{"url":"https://rust-lang.github.io/async-book/","title":"Async Book","content":"The Rust Async Book.","engine":"brave","score":1.2,"category":"general","engines":["brave"],"publishedDate":"2024-06-01"},{"url":"https://example.com/third","title":"Third is cut by maxResults","content":"x","engine":"startpage","score":null},{"url":"https://example.com/fourth","title":"Fourth is cut too","content":"y","engine":"startpage"}],"answers":["Rust is a systems programming language."],"corrections":null,"infoboxes":[],"suggestions":["rust async"],"unresponsive_engines":[["startpage","timeout"]],"number_of_results":4}
                    JSON)],
            ],
            'searxng search language and snippets' => [
                'provider' => 'searxng', 'action' => 'search', 'config' => $searxng,
                'request' => ['query' => 'énergie', 'language' => 'fr-FR', 'includeSnippets' => false, 'maxResults' => 20],
                'responses' => [self::jsonResponse('https://search.test/search*', '{"results":[{"url":"https://example.fr/","title":"Exemple","content":"hidden","engine":"qwant","score":0.5}]}')],
            ],
            'searxng search missing results' => [
                'provider' => 'searxng', 'action' => 'search', 'config' => $searxng,
                'request' => ['query' => 'nothing'],
                'responses' => [self::jsonResponse('https://search.test/search*', '{"unresponsive_engines":[]}')],
            ],
            'searxng search without base url' => [
                'provider' => 'searxng', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x'],
                'responses' => [],
            ],
            'searxng search http 403' => [
                'provider' => 'searxng', 'action' => 'search', 'config' => $searxng,
                'request' => ['query' => 'x'],
                'responses' => [self::jsonResponse('https://search.test/search*', '{"message":"Forbidden"}', 403)],
            ],
        ];
    }

    /** Model-built-in search tools: OpenAI Responses and Anthropic Messages. */
    private static function nativeSearchProviderCases(): array
    {
        $keys = self::providerKeys();

        return [
            // OpenAI native ---------------------------------------------------------------
            'openai native search citations' => [
                'provider' => 'openai_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust async runtimes compared', 'includeAnswer' => true],
                'responses' => [self::jsonResponse('https://api.openai.com/v1/responses', <<<'JSON'
                    {"id":"resp_67c9a1f2b3d4e5f6","object":"response","created_at":1750000000,"status":"completed","model":"gpt-5","output":[{"id":"rs_1","type":"web_search_call","status":"completed","action":{"type":"search","query":"rust async runtimes compared","sources":[{"type":"url","url":"https://tokio.rs/"}]}},{"id":"msg_1","type":"message","status":"completed","role":"assistant","content":[{"type":"output_text","text":"Tokio and smol are the two most used asynchronous runtimes for Rust.","annotations":[{"type":"url_citation","start_index":0,"end_index":5,"url":"https://tokio.rs/","title":"Tokio"},{"type":"url_citation","start_index":10,"end_index":14,"url":"https://github.com/smol-rs/smol","title":"smol"},{"type":"file_citation","file_id":"file-1","quote":"ignored"},{"type":"url_citation","start_index":0,"end_index":5,"url":"https://tokio.rs/","title":"Tokio again"}]}]}],"output_text":"Tokio and smol are the two most used asynchronous runtimes for Rust.","usage":{"input_tokens":300,"output_tokens":40,"total_tokens":340},"error":null}
                    JSON)],
            ],
            'openai native search text assembled from output' => [
                'provider' => 'openai_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'no citations', 'includeSnippets' => false],
                'responses' => [self::jsonResponse('https://api.openai.com/v1/responses', <<<'JSON'
                    {"id":"resp_2","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"  First part.  "},{"type":"refusal","refusal":"no"},{"type":"output_text","text":42}]},{"type":"message","content":[{"type":"output_text","text":"Second part."}]}],"usage":null}
                    JSON)],
            ],
            'openai native search live with domain filter' => [
                'provider' => 'openai_native', 'action' => 'search', 'config' => $keys + ['web.providers.openai_native.model' => 'g-4.1-mini', 'web.providers.openai_native.base_url' => 'https://gateway.example/openai/v1/'],
                'request' => ['query' => 'live', 'mode' => 'live', 'allowedDomains' => ['Example.COM', 'https://docs.rs/x'], 'timeoutSeconds' => 60],
                'responses' => [self::jsonResponse('https://gateway.example/openai/v1/responses', '{"id":"resp_3","output":[]}')],
            ],
            'openai native search citation without url is skipped' => [
                'provider' => 'openai_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'x'],
                'responses' => [self::jsonResponse('https://api.openai.com/v1/responses', '{"output":[{"content":[{"type":"output_text","text":"Answer.","annotations":[{"type":"url_citation","title":"No url"}]}]}]}')],
            ],
            'openai native search http 500' => [
                'provider' => 'openai_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.openai.com/v1/responses', '{"error":{"message":"provider down","type":"server_error","code":"internal_error"}}', 500)],
            ],
            'openai native search missing key' => [
                'provider' => 'openai_native', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],

            // Anthropic native ------------------------------------------------------------
            'anthropic native search citations' => [
                'provider' => 'anthropic_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'rust async runtimes compared'],
                'responses' => [self::jsonResponse('https://api.anthropic.com/v1/messages', <<<'JSON'
                    {"id":"msg_01Hc9kZ8r7W6v5X4","type":"message","role":"assistant","model":"claude-sonnet-4-20250514","content":[{"type":"server_tool_use","id":"srvtoolu_01A1","name":"web_search","input":{"query":"rust async runtimes compared"}},{"type":"web_search_tool_result","tool_use_id":"srvtoolu_01A1","content":[{"type":"web_search_result","title":"Tokio","url":"https://tokio.rs/","encrypted_content":"EqgfCioIAxgCIiQ3YmU4","page_age":"Jan 12, 2026"},{"type":"web_search_result","title":"smol","url":"https://github.com/smol-rs/smol","page_age":null}]},{"type":"text","text":"  Tokio is the most widely used asynchronous runtime for Rust. ","citations":[{"type":"web_search_result_location","url":"https://tokio.rs/","title":"Tokio","encrypted_index":"Eo8BCioIAhgCIJDz7a0B"},{"type":"web_search_result_location","url":"https://github.com/smol-rs/smol","title":"smol"},{"type":"char_location","cited_text":"ignored","document_index":0}]}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":3621,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":220,"server_tool_use":{"web_search_requests":2},"service_tier":"standard"}}
                    JSON)],
            ],
            'anthropic native search without citations' => [
                'provider' => 'anthropic_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'no citations'],
                'responses' => [self::jsonResponse('https://api.anthropic.com/v1/messages', '{"id":"msg_2","content":[{"type":"text","text":"No sources were needed."}],"usage":{"input_tokens":10,"output_tokens":5}}')],
            ],
            'anthropic native search blocked domains and limits' => [
                'provider' => 'anthropic_native', 'action' => 'search', 'config' => $keys + ['web.providers.anthropic_native.model' => 'claude-opus-4-1', 'web.providers.anthropic_native.max_uses' => 2],
                'request' => ['query' => 'x', 'blockedDomains' => ['reddit.com'], 'maxResults' => 2, 'includeSnippets' => false, 'timeoutSeconds' => 90],
                'responses' => [self::jsonResponse('https://api.anthropic.com/v1/messages', '{"id":"msg_3","content":[{"type":"text","text":"Answer.","citations":[{"type":"web_search_result_location","url":"https://example.com/a","title":"A"},{"url":"https://example.com/b","title":"B"}]}],"usage":{"input_tokens":1,"output_tokens":1}}')],
            ],
            'anthropic native search http 500' => [
                'provider' => 'anthropic_native', 'action' => 'search', 'config' => $keys,
                'request' => ['query' => 'down'],
                'responses' => [self::jsonResponse('https://api.anthropic.com/v1/messages', '{"type":"error","error":{"type":"api_error","message":"provider down"}}', 500)],
            ],
            'anthropic native search missing key' => [
                'provider' => 'anthropic_native', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],
        ];
    }

    /** The remote MCP search tool with its chat fallback, and the reader. */
    private static function zaiProviderCases(): array
    {
        $key = ['web.providers.zai.api_key' => 'zai-key'];
        $mcp = 'https://api.z.ai/api/mcp/web_search_prime/mcp';
        $chat = 'https://api.z.ai/api/coding/paas/v4/chat/completions';
        $headers = ['Content-Type' => 'application/json'];

        $initialized = self::response($mcp, <<<'JSON'
            {"jsonrpc":"2.0","id":0,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"zai-web-search-prime","version":"1.0"}}}
            JSON, 200, $headers + ['mcp-session-id' => '8f6c3a1e-5b2d-4c7e-9f0a-1b2c3d4e5f60']);
        $acknowledged = self::response($mcp, '', 202, $headers);

        $items = [
            ['title' => 'Z.AI Search Result', 'link' => 'https://example.com/result', 'content' => 'A useful result.', 'media' => 'example.com', 'publish_date' => '2026-05-24', 'icon' => 'https://sfile.chatglm.cn/searchImage/sohu_icon_new.jpg', 'refer' => 'ref_1'],
            ['title' => 'Blocked Source', 'link' => 'https://ads.example.com/x', 'content' => 'Filtered by blocked domain.', 'media' => 'ads.example.com', 'publish_date' => '2025-05-23'],
            ['title' => 'No Link', 'content' => 'Skipped.'],
            ['link' => 'https://plain.example.org', 'content' => 'Title falls back to the URL.'],
            ['title' => 123, 'link' => 'https://example.com/numeric-title', 'content' => 456, 'publish_date' => '2025-01-01T00:00:00Z', 'media' => null],
        ];

        $toolCall = fn (string $text, bool $isError = false): string => "event: message\ndata: ".json_encode([
            'jsonrpc' => '2.0',
            'id' => 1,
            'result' => array_filter(['content' => [['type' => 'text', 'text' => $text]], 'isError' => $isError ?: null]),
        ], JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE)."\n\n";

        $mcpResults = fn (array $results, int $status = 200): array => self::response($mcp, $toolCall(json_encode($results, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE)), $status, ['Content-Type' => 'text/event-stream']);

        $chatReply = fn (string $content, int $status = 200): array => self::jsonResponse($chat, json_encode([
            'choices' => [['finish_reason' => 'stop', 'index' => 0, 'message' => ['content' => $content, 'role' => 'assistant']]],
            'created' => 1748311718,
            'id' => '20250527100811da2f8f7243f94b02',
            'model' => 'glm-5.1',
            'request_id' => '20250527100811da2f8f7243f94b02',
            'usage' => ['completion_tokens' => 868, 'prompt_tokens' => 4199, 'total_tokens' => 5067],
        ], JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE), $status);

        $fenced = json_encode(['answer' => 'Fenced answer', 'results' => [['title' => 'Fenced Result', 'url' => 'https://example.com/fenced', 'source' => 'example.com', 'snippet' => 'Snippet']]], JSON_UNESCAPED_SLASHES);

        return [
            'zai search remote mcp results' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'adapter based web search for providers', 'blockedDomains' => ['ads.example.com'], 'searchDepth' => 'advanced', 'allowedDomains' => ['Example.com', 'example.org']],
                'responses' => [$initialized, $acknowledged, $mcpResults($items)],
            ],
            'zai search without snippets keeps source and date' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'adapter based web search without snippets shown', 'includeSnippets' => false, 'maxResults' => 3],
                'responses' => [$initialized, $acknowledged, $mcpResults($items)],
            ],
            'zai search rate limited' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'rate limit please now'],
                'responses' => [self::response($mcp, 'Too Many Requests', 429, ['Content-Type' => 'text/plain'])],
            ],
            'zai search mcp failure falls back to chat json' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'provider manager fallbacks explained in depth', 'includeAnswer' => true],
                'responses' => [
                    self::response($mcp, 'Internal Server Error', 500, ['Content-Type' => 'text/plain']),
                    $chatReply(json_encode(['answer' => 'Use a provider manager with fallbacks.', 'results' => [['title' => 'Provider Manager Notes', 'url' => 'https://example.com/providers', 'source' => 'example.com', 'published_at' => '2026-05-24', 'snippet' => 'Fallback providers keep the tool flexible.']]], JSON_UNESCAPED_SLASHES)),
                ],
            ],
            'zai search short query prefers chat results' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'zai'],
                'responses' => [$initialized, $acknowledged, $mcpResults([['title' => 'MCP Result', 'link' => 'https://example.com/mcp', 'content' => 'From MCP.']]), $chatReply('```json'."\n".$fenced."\n".'```')],
            ],
            'zai search chat line fallback' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'line search'],
                'responses' => [$initialized, $acknowledged, $mcpResults([]), $chatReply("Line Result | https://example.com/line | example.com | 2026-05-24\nNo URL here | example.com | x | y\n | https://example.com/untitled | src\nhttps://example.com/only-url | a | b | c | d\nBlocked | https://ads.example.com/b | s | 2026-01-01")],
            ],
            'zai search chat json keeps mcp results when chat fails' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'chat malformed'],
                'responses' => [$initialized, $acknowledged, $mcpResults([['title' => 'Kept', 'link' => 'https://example.com/kept', 'content' => 'From MCP.']]), $chatReply('not json and not pipe delimited')],
            ],
            'zai search chat http failure keeps mcp results' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'chat down'],
                'responses' => [$initialized, $acknowledged, $mcpResults([['title' => 'Kept', 'link' => 'https://example.com/kept', 'content' => 'From MCP.']]), $chatReply('{"error":"upstream"}', 502)],
            ],
            'zai search chat payload with invalid urls' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'i', 'includeAnswer' => true],
                'responses' => [$initialized, $acknowledged, $mcpResults([]), $chatReply(json_encode(['answer' => '  ', 'results' => [
                    ['title' => 'Not a url', 'url' => 'example dot com'],
                    ['url' => 'https://example.com/untitled', 'snippet' => ' Snippet ', 'source' => '', 'published_at' => ' '],
                    'text item',
                    ['title' => 'Full', 'url' => 'https://full.example/x', 'snippet' => 's', 'source' => 'Full Example', 'published_at' => '2026-02-02'],
                ]], JSON_UNESCAPED_SLASHES))],
            ],
            'zai search tool error payload falls back to chat' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'tool error'],
                'responses' => [$initialized, $acknowledged, self::response($mcp, $toolCall('Search is unavailable for this account.', true), 200, ['Content-Type' => 'text/event-stream']), $chatReply('{"results":[]}')],
            ],
            'zai search mcp error object is not a rate limit' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key,
                'request' => ['query' => 'json error'],
                'responses' => [
                    self::response($mcp, '{"jsonrpc":"2.0","error":{"code":1302,"message":"Insufficient balance"}}', 200, $headers),
                    $chatReply('Title | https://example.com/after-error | src | 2026-03-03'),
                ],
            ],
            'zai search custom urls' => [
                'provider' => 'zai', 'action' => 'search', 'config' => $key + ['web.providers.zai.remote_url' => 'https://mcp-proxy.example/search', 'web.providers.zai.base_url' => 'https://chat-proxy.example/v4/', 'web.providers.zai.chat_model' => 'glm-9'],
                'request' => ['query' => 'custom endpoints'],
                'responses' => [
                    self::response('https://mcp-proxy.example/search', '{"result":{}}', 200, $headers),
                    self::response('https://mcp-proxy.example/search', '', 202, $headers),
                    self::response('https://mcp-proxy.example/search', $toolCall('[]'), 200, ['Content-Type' => 'text/event-stream']),
                    self::jsonResponse('https://chat-proxy.example/v4/chat/completions', '{"choices":[{"message":{"content":"Chat | https://example.com/chat | chat | 2026-04-04"}}]}'),
                ],
            ],
            'zai search missing key' => [
                'provider' => 'zai', 'action' => 'search',
                'request' => ['query' => 'needs key'],
                'responses' => [],
            ],

            'zai reader fetch' => [
                'provider' => 'zai', 'action' => 'fetch', 'config' => $key,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.z.ai/api/coding/paas/v4/reader', <<<'JSON'
                    {"request_id":"req_123","model":"reader","reader_result":{"title":"Reader Title","url":"https://example.com/final-page","content":"# Reader Title\n\nIntro.\n\n## Details\n\nReader content.","metadata":{"site":"example","description":"A described page.","keywords":"a, b","published_time":"2026-05-24T00:00:00Z"}},"usage":{"prompt_tokens":0,"completion_tokens":0,"total_tokens":0}}
                    JSON)],
            ],
            'zai reader fetch text format' => [
                'provider' => 'zai', 'action' => 'fetch', 'config' => $key,
                'request' => ['url' => 'https://example.com/page', 'format' => 'text', 'timeoutSeconds' => 15],
                'responses' => [self::jsonResponse('https://api.z.ai/api/coding/paas/v4/reader', '{"model":null,"request_id":"  ","reader_result":{"title":"","content":"**Bold** and `code` text.\n\n- one\n- two","url":null}}')],
            ],
            'zai reader fetch without reader result' => [
                'provider' => 'zai', 'action' => 'fetch', 'config' => $key,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::jsonResponse('https://api.z.ai/api/coding/paas/v4/reader', '{"error":{"code":"1211","message":"invalid url"}}')],
            ],
            'zai reader fetch http 500' => [
                'provider' => 'zai', 'action' => 'fetch', 'config' => $key,
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://api.z.ai/api/coding/paas/v4/reader', str_repeat('z', 1100), 500, ['Content-Type' => 'text/plain'])],
            ],
            'zai reader fetch missing key' => [
                'provider' => 'zai', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [],
            ],
            'zai reader fetch private target is not sent' => [
                'provider' => 'zai', 'action' => 'fetch', 'config' => $key,
                'request' => ['url' => 'https://intranet.example/page'],
                'guard' => ['host_ips' => ['intranet.example' => ['fd00::1']]],
                'responses' => [],
            ],
        ];
    }

    /** Direct HTTP fetch through the guard: content types, status classes and encodings. */
    private static function directFetchCases(): array
    {
        $html = ['Content-Type' => 'text/html; charset=utf-8'];

        return [
            'direct fetch html page' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://example.com/page', self::guidePage(), 200, $html)],
            ],
            'direct fetch html without charset' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://example.com/page', '<html><head><title>No Charset</title></head><body><p>Body.</p></body></html>', 200, ['Content-Type' => 'text/html'])],
            ],
            'direct fetch xhtml' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/page.xhtml'],
                'responses' => [self::response('https://example.com/page.xhtml', '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>X</title></head><body><p>XHTML body.</p></body></html>', 200, ['Content-Type' => 'application/xhtml+xml; charset=UTF-8'])],
            ],
            'direct fetch html with another declared charset' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/latin1'],
                'responses' => [self::response('https://example.com/latin1', '<html><head><title>Latin</title></head><body><p>Café</p></body></html>', 200, ['Content-Type' => 'text/html; charset=ISO-8859-1'])],
            ],
            'direct fetch uppercase content type' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/case'],
                'responses' => [self::response('https://example.com/case', "  Body text.  \n", 200, ['Content-Type' => 'TEXT/PLAIN; charset=UTF-8'])],
            ],
            'direct fetch plain text' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/robots.txt', 'format' => 'html', 'timeoutSeconds' => 4],
                'responses' => [self::response('https://example.com/robots.txt', "\nUser-agent: *\nDisallow: /private\n", 200, ['Content-Type' => 'text/plain'])],
            ],
            'direct fetch without content type' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/plain'],
                'responses' => [self::response('https://example.com/plain', 'No content type at all.', 200)],
            ],
            'direct fetch gzip body' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/gzip'],
                'responses' => [['url' => 'https://example.com/gzip', 'status' => 200, 'headers' => ['Content-Type' => 'text/plain', 'Content-Encoding' => 'gzip'], 'body_base64' => self::GZIP_BODY]],
            ],
            'direct fetch gzip html' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/gzip-html'],
                'responses' => [['url' => 'https://example.com/gzip-html', 'status' => 200, 'headers' => ['Content-Type' => 'text/html', 'Content-Encoding' => 'GZIP'], 'body_base64' => self::GZIP_HTML]],
            ],
            'direct fetch deflate body' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/deflate'],
                'responses' => [['url' => 'https://example.com/deflate', 'status' => 200, 'headers' => ['Content-Type' => 'text/plain', 'Content-Encoding' => 'deflate'], 'body_base64' => self::DEFLATE_BODY]],
            ],
            'direct fetch zlib wrapper body' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/zlib'],
                'responses' => [['url' => 'https://example.com/zlib', 'status' => 200, 'headers' => ['Content-Type' => 'text/plain', 'Content-Encoding' => 'deflate'], 'body_base64' => self::ZLIB_BODY]],
            ],
            'direct fetch unknown encoding is left alone' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/br'],
                'responses' => [self::response('https://example.com/br', 'Already decoded by the server.', 200, ['Content-Type' => 'text/plain', 'Content-Encoding' => 'br'])],
            ],
            'direct fetch corrupt gzip is returned raw' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/broken'],
                'responses' => [self::response('https://example.com/broken', 'not really gzip', 200, ['Content-Type' => 'text/plain', 'Content-Encoding' => 'gzip'])],
            ],
            'direct fetch over the byte limit' => [
                'provider' => 'direct', 'action' => 'fetch', 'config' => ['web.fetch.max_bytes' => 4],
                'request' => ['url' => 'https://example.com/large'],
                'responses' => [self::response('https://example.com/large', 'too large', 200, ['Content-Type' => 'text/plain'])],
            ],
            'direct fetch gzip expanding over the byte limit' => [
                'provider' => 'direct', 'action' => 'fetch', 'config' => ['web.fetch.max_bytes' => 32],
                'request' => ['url' => 'https://example.com/bomb'],
                'responses' => [['url' => 'https://example.com/bomb', 'status' => 200, 'headers' => ['Content-Type' => 'text/plain', 'Content-Encoding' => 'gzip'], 'body_base64' => self::GZIP_HTML]],
            ],
            'direct fetch 404 is permanent' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/missing'],
                'responses' => [self::response('https://example.com/missing', 'Not Found', 404, ['Content-Type' => 'text/html'])],
            ],
            'direct fetch 403 is permanent' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/forbidden'],
                'responses' => [self::response('https://example.com/forbidden', '', 403)],
            ],
            'direct fetch 429 is transient' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/limited'],
                'responses' => [self::response('https://example.com/limited', '', 429)],
            ],
            'direct fetch 408 is transient' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/timeout'],
                'responses' => [self::response('https://example.com/timeout', '', 408)],
            ],
            'direct fetch 500 is transient' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/broken-server'],
                'responses' => [self::response('https://example.com/broken-server', 'oops', 500, ['Content-Type' => 'text/plain'])],
            ],
            'direct fetch 204' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/nothing'],
                'responses' => [self::response('https://example.com/nothing', '', 204)],
            ],
            'direct fetch unsupported content type' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/data.json'],
                'responses' => [self::response('https://example.com/data.json', '{"ok":true}', 200, ['Content-Type' => 'application/json'])],
            ],
            'direct fetch image' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/logo.svg'],
                'responses' => [self::response('https://example.com/logo.svg', '<svg xmlns="http://www.w3.org/2000/svg"/>', 200, ['Content-Type' => 'image/svg+xml'])],
            ],
            'direct fetch text with special parameters' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/data.xml'],
                'responses' => [self::response('https://example.com/data.xml', "<note><to>You</to></note>\n", 200, ['Content-Type' => 'text/xml; charset=utf-8'])],
            ],
            'direct fetch configured private host is allowed' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'http://opencompany.test/w/default/chat'],
                'guard' => ['host_ips' => ['opencompany.test' => ['127.0.0.1']], 'allowed_private_hosts' => ['opencompany.test']],
                'responses' => [self::response('http://opencompany.test/w/default/chat', '<html><body><main><h1>Local</h1><p>Local page.</p></main></body></html>', 200, $html)],
            ],
            'direct fetch localhost is blocked' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'http://localhost/test'],
                'responses' => [],
            ],
            'direct fetch localhost subdomain is blocked' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'http://service.localhost/test'],
                'responses' => [],
            ],
            'direct fetch metadata host is blocked even if configured' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'http://metadata.google.internal/computeMetadata/v1'],
                'guard' => ['allowed_private_hosts' => ['metadata.google.internal']],
                'responses' => [],
            ],
            'direct fetch file scheme is refused' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'file:///etc/passwd'],
                'responses' => [],
            ],
            'direct fetch missing host is refused' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https:///missing-host'],
                'responses' => [],
            ],
            'direct fetch overlong url is refused' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/'.str_repeat('a', 2050)],
                'responses' => [],
            ],
            'direct fetch credentials are refused' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://user:pass@example.com'],
                'responses' => [],
            ],
            'direct fetch metadata address is blocked' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'http://169.254.169.254/latest/meta-data'],
                'responses' => [],
            ],
            'direct fetch private address is blocked without opt-in' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/private'],
                'guard' => ['host_ips' => ['example.com' => ['10.0.0.5']]],
                'responses' => [],
            ],
            'direct fetch private ipv6 is blocked' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/v6'],
                'guard' => ['host_ips' => ['example.com' => ['fd00::1']]],
                'responses' => [],
            ],
            'direct fetch mixed public and private answers are blocked' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://example.com/mixed'],
                'guard' => ['host_ips' => ['example.com' => ['93.184.216.34', '192.168.1.1']]],
                'responses' => [],
            ],
            'direct fetch unresolved host' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => 'https://nx.example/'],
                'guard' => ['host_ips' => ['nx.example' => []]],
                'responses' => [],
            ],
            'direct fetch blank url' => [
                'provider' => 'direct', 'action' => 'fetch',
                'request' => ['url' => '  '],
                'responses' => [],
            ],
            'direct fetch custom user agent' => [
                'provider' => 'direct', 'action' => 'fetch', 'config' => ['web.fetch.user_agent' => 'OpenCompanyBot/1.0 (+https://opencompany.test)'],
                'request' => ['url' => 'https://example.com/page'],
                'responses' => [self::response('https://example.com/page', '<main><p>Custom agent.</p></main>', 200, $html)],
            ],
        ];
    }

    /** Large response bodies shared by many cases; each fixture stores them once. */
    public static function assets(): array
    {
        return ['guide_page' => self::guidePage()];
    }

    /** The page the direct fetch and tool scenarios use. */
    public static function guidePage(): string
    {
        return str_replace('[REPEAT80]', str_repeat('Important details. ', 80), <<<'HTML'
            <!DOCTYPE html>
            <html lang="en">
            <head>
                <meta charset="utf-8">
                <title>Guide</title>
                <meta name="description" content="A short guide.">
                <link rel="canonical" href="https://example.com/guide">
            </head>
            <body>
                <nav><a href="/">Home</a> | <a href="/docs">Docs</a></nav>
                <main>
                    <h1>Intro</h1>
                    <p>First section.</p>
                    <h2>Deep Dive</h2>
                    <p>[REPEAT80]</p>
                    <h2>Summary</h2>
                    <p>Wrapping up.</p>
                </main>
                <footer>© Example</footer>
            </body>
            </html>
            HTML);
    }

    /** HTML to markdown, markdown outline and sections, and markdown to plain text. */
    public static function extractionCases(): array
    {
        return [
            'article with main and noise' => ['kind' => 'html', 'url' => 'https://example.com/article', 'input' => <<<'HTML'
                <!DOCTYPE html>
                <html lang="en">
                <head>
                    <title>Asynchronous Programming in Rust - The Rust Programming Language</title>
                    <meta name="description" content="Rust provides an async/await mechanism.">
                    <meta property="og:title" content="AsyncBook">
                    <meta name="viewport" content="width=device-width, initial-scale=1">
                    <link rel="canonical" href="https://rust-lang.github.io/async-book/01_getting_started/01_chapter.html">
                    <link rel="alternate" href="https://example.com/fr">
                    <style>body { margin: 0 }</style>
                    <script>window.tracking = true;</script>
                </head>
                <body>
                    <nav aria-label="Primary">
                        <ul><li><a href="/">Home</a></li><li><a href="/chapters">Chapters</a></li></ul>
                    </nav>
                    <main id="content">
                        <h1>Hello, Async!</h1>
                        <p>Rust provides an <em>async</em> mechanism, called <strong>async/await</strong>, for writing asynchronous code.</p>
                        <h2>Async in Rust</h2>
                        <p>Concurrency and parallelism are <a href="https://en.wikipedia.org/wiki/Concurrency_(computer_science)">extensively used</a> &amp; documented.</p>
                        <ul>
                            <li>Futures are <code>lazy</code>.</li>
                            <li>Async is <b>zero-cost</b>.</li>
                        </ul>
                        <blockquote cite="https://example.com/q"><p>Async is a mindset.</p></blockquote>
                        <pre><code class="language-rust">async fn main() {
                    let x = get_x().await;
                }</code></pre>
                        <h3>Details</h3>
                        <table><thead><tr><th>Runtime</th><th>Threads</th></tr></thead><tbody><tr><td>Tokio</td><td>multi</td></tr><tr><td>smol</td><td>any</td></tr></tbody></table>
                        <!-- a comment that must vanish -->
                        <p>Closing paragraph.</p>
                    </main>
                    <aside><h4>Related</h4><p>Aside content.</p></aside>
                    <footer><p>Footer text.</p></footer>
                </body>
                </html>
                HTML],
            'blog article root' => ['kind' => 'html', 'url' => 'https://blog.example/posts/hello', 'input' => <<<'HTML'
                <html>
                <head><title>Hello World — Blog</title><meta name="description" content="Saying &quot;hello&quot; the hard way."></head>
                <body>
                <div class="site-header"><div class="logo">Blog</div><div class="menu"><a href="/">Archive</a></div></div>
                <article class="post">
                    <header class="post-header">
                        <h1>Hello World</h1>
                        <p><time datetime="2026-01-02">January 2, 2026</time> by <a href="/authors/ada" rel="author">Ada</a></p>
                    </header>
                    <p>First paragraph with <a href="https://example.com/ref">a reference</a> and <abbr title="HyperText Markup Language">HTML</abbr>.</p>
                    <figure>
                        <img src="/chart.png" alt="A chart that is dropped">
                        <figcaption>Figure 1: A chart.</figcaption>
                    </figure>
                    <h2>Steps</h2>
                    <ol>
                        <li><p>Read the <a href="/docs">documentation</a>.</p></li>
                        <li>Write <code>cargo build</code>
                        <li>Ship it
                    </ol>
                    <h2>Notes</h2>
                    <ul><li>one<ul><li>nested <em>a</em></li><li>nested b</li></ul></li><li>two</li></ul>
                    <p>Tags: <a href="/tags/rust">rust</a>, <a href="/tags/async">async</a></p>
                </article>
                <div class="site-footer">© 2026 Blog</div>
                </body>
                </html>
                HTML],
            'docs page role main' => ['kind' => 'html', 'url' => 'https://docs.example/reference', 'input' => <<<'HTML'
                <!doctype html>
                <html class="no-js">
                <head>
                    <title>Reference | Docs</title>
                    <meta content="Reference docs" property="og:description">
                    <meta http-equiv="content-type" content="text/html; charset=utf-8">
                </head>
                <body>
                <nav class="breadcrumb"><a href="/">Docs</a> / <a href="/api">API</a> / Reference</nav>
                <div role="main">
                    <h1>Reference <code>v2</code></h1>
                    <p>Install with <code>cargo add docs</code>.</p>
                    <h2>Terminology</h2>
                    <dl><dt>Document</dt><dd>A unit of content.</dd><dt>Record</dt><dd>A row in a table.</dd></dl>
                    <h2>Methods</h2>
                    <ul>
                        <li><code>list()</code> returns <var>records</var></li>
                        <li><code>get(id)</code></li>
                    </ul>
                    <h2>Errors</h2>
                    <pre><code>{
                  "error": "not_found",
                  "status": 404
                }</code></pre>
                </div>
                <div class="feedback"><button type="button">Was this helpful?</button></div>
                </body>
                </html>
                HTML],
            'class content root' => ['kind' => 'html', 'url' => 'https://wp.example/post-1', 'input' => <<<'HTML'
                <html><head><title>Post 1</title></head><body>
                <div id="page">
                    <div class="masthead"><h1>Site</h1><p>Slogan that stays because it is not a nav element.</p></div>
                    <div class="entry-content wp-content content content-area narrow">
                        <h1>Post 1</h1>
                        <p>Only this block is the content root.</p>
                        <p>Second paragraph.</p>
                    </div>
                    <div class="sidebar"><p>Sidebar outside the root.</p></div>
                </div>
                </body></html>
                HTML],
            'class post and entry roots' => ['kind' => 'html', 'url' => 'https://legacy.example/a', 'input' => <<<'HTML'
                <html><head><title>T</title></head><body>
                <div class="article post post-extended">Post root.</div>
                <div class="blog-entry entry">Entry root is ignored once post matched.</div>
                </body></html>
                HTML],
            'class entry root' => ['kind' => 'html', 'url' => 'https://legacy.example/b', 'input' => <<<'HTML'
                <body><p>Before.</p><section class="entry">Entry root.</section><p>After.</p></body>
                HTML],
            'fragment without body' => ['kind' => 'html', 'url' => 'https://example.com/frag', 'input' => <<<'HTML'
                <h1>Fragment</h1>
                <p>Just a fragment.</p>
                HTML],
            'body text only' => ['kind' => 'html', 'url' => 'https://example.com/text', 'input' => '<body>Just text<br>second line &amp; more</body>'],
            'noise elements' => ['kind' => 'html', 'url' => 'https://example.com/noise', 'input' => <<<'HTML'
                <html><head><title>Noise</title><style>.a{}</style></head><body>
                <div hidden><p>Hidden by attribute</p></div>
                <div aria-hidden="true"><p>Hidden from screen readers</p></div>
                <div aria-hidden="false"><p>Shown to everyone</p></div>
                <div data-hidden="true"><p>Shown, data attribute only</p></div>
                <template><p>Template content</p></template>
                <noscript><p>Enable JavaScript</p></noscript>
                <svg width="10" height="10"><title>SVG title</title><circle r="4"/></svg>
                <canvas id="c">Canvas fallback</canvas>
                <iframe src="https://ads.example"></iframe>
                <form action="/search"><input name="q" value="query"><select><option>One</option></select><textarea>text</textarea></form>
                <button type="submit">Search</button>
                <p>Kept paragraph.</p>
                <span hidden>inline hidden</span>
                </body></html>
                HTML],
            'inline formatting' => ['kind' => 'html', 'url' => 'https://example.com/inline', 'input' => <<<'HTML'
                <body>
                <p>Plain <strong>strong</strong> <b>bold</b> <em>emphasis</em> <i>italic</i> <code>inline code</code> <span>span</span> <small>small</small> <mark>mark</mark> <sup>2</sup> <sub>k</sub> <u>underline</u> <s>strike</s> text.</p>
                <p>Empty <strong></strong> <em>   </em> <code></code> markers.</p>
                <p>Line one<br>Line two<br><br>Line four</p>
                <p><strong>nested <em>both</em></strong> and <code>a <b>bold</b> word</code></p>
                <address>Example Inc, 1 Main St</address>
                <hr>
                <details><summary>More</summary><p>Details content.</p></details>
                </body>
                HTML],
            'links variants' => ['kind' => 'html', 'url' => 'https://example.com/links', 'input' => <<<'HTML'
                <body><p>
                <a href="https://example.com/abs">absolute</a>
                <a href="/rel">relative</a>
                <a href="#anchor">anchor</a>
                <a href="">empty href</a>
                <a>no href</a>
                <a href="https://example.com/x">  padded text  </a>
                <a href="https://example.com/img"><img src="x.png" alt="alt is lost"></a>
                <a href="https://example.com/nested"><span>nested</span> <b>text</b></a>
                <a href="https://example.com/query?a=1&amp;b=2">query</a>
                <a href="mailto:hi@example.com">mail</a>
                <a href="javascript:void(0)">click</a>
                <a href="https://example.com/empty-text">   </a>
                <a href="  https://example.com/padded-href  ">padded href</a>
                </p></body>
                HTML],
            'entities' => ['kind' => 'html', 'url' => 'https://example.com/entities', 'input' => <<<'HTML'
                <html><head><title>Fish &amp; Chips &mdash; Café &quot;Quoted&quot; &copy; 2026 &#174;</title></head><body>
                <p>Amp &amp; lt &lt; gt &gt; quot &quot; apos &apos; &#039; nbsp&nbsp;space mdash&mdash; copy &copy; hellip&hellip; eacute &eacute; laquo &laquo;raquo &raquo; euro &euro; ndash&ndash; trade &trade; tab&#9;here newline&#10;inside numeric &#8212; hex &#x1F600; amp &AMP; quot &QUOT; lt &LT;</p>
                <p>Double encoded: &amp;amp; &amp;lt; &amp;gt; &amp;copy; &amp;nbsp; &amp;#38; &amp;quot;x&amp;quot;</p>
                <p>Code sample showing markup: &lt;div class=&quot;a&quot;&gt;&lt;/div&gt; and &lt;b&gt;bold&lt;/b&gt;</p>
                <p>Literal braces { } and backslash \ and stars *bold* and under_scores and [brackets] and `ticks`.</p>
                </body></html>
                HTML],
            'whitespace' => ['kind' => 'html', 'url' => 'https://example.com/ws', 'input' => "<body>\n\n\t<h1>\n\t\tSpaced   out\n\t\theading\n\t</h1>\n  <p>\n    Words\t\twith      runs\n    of spaces\n    and\n\tnewlines.\n  </p>\n<p>Trailing spaces   \n</p>\n<pre>  keep   this\n    exactly  </pre>\n<p>after</p>\n</body>\n"],
            'pre blocks' => ['kind' => 'html', 'url' => 'https://example.com/pre', 'input' => <<<'HTML'
                <body>
                <pre><code>if (a &lt; b &amp;&amp; c &gt; d) { run(); }</code></pre>
                <pre></pre>
                <pre>   </pre>
                <pre><code><span class="kw">fn</span> main() { <span class="macro">println!</span>(<span class="str">"hi"</span>); }</code></pre>
                <p>Between.</p>
                <pre>multi
                line
                </pre>
                </body>
                HTML],
            'lists' => ['kind' => 'html', 'url' => 'https://example.com/lists', 'input' => <<<'HTML'
                <body>
                <h2>Shopping</h2>
                <ul><li>Apples</li><li>Pears<ul><li>Conference</li><li>Williams</li></ul></li><li></li><li>   </li></ul>
                <h2>Steps</h2>
                <ol><li>First</li><li>Second<ol><li>Second a</li><li>Second b</li></ol></li><li>Third</li></ol>
                <dl><dt>Term</dt><dd>Definition</dd><dt>Term 2<dd>Definition 2</dd></dl>
                <p>Paragraph <ul><li>list inside p without closing p</li></ul></p>
                <menu><li>Menu item</li></menu>
                </body>
                HTML],
            'headings levels' => ['kind' => 'html', 'url' => 'https://example.com/headings', 'input' => <<<'HTML'
                <body>
                <h1>Title with <code>inline code</code> &amp; <em>emphasis</em></h1>
                <h2>Repeat</h2><p>One</p>
                <h3>Repeat</h3><p>Two</p>
                <h4>Ünicode — Ünicode</h4><p>Three</p>
                <h5>!!!</h5><p>Four</p>
                <h6>2024</h6><p>Five</p>
                <h2>  Padded heading  </h2>
                <h2></h2>
                <h2>   </h2>
                <h7>Not a heading tag</h7>
                <p># Not a markdown heading</p>
                <p>## Neither</p>
                </body>
                HTML],
            'tables' => ['kind' => 'html', 'url' => 'https://example.com/tables', 'input' => <<<'HTML'
                <body>
                <table>
                  <caption>Comparisons</caption>
                  <colgroup><col><col></colgroup>
                  <thead><tr><th scope="col">Name</th><th>Value</th></tr></thead>
                  <tbody>
                    <tr><td>Alpha</td><td>1</td></tr>
                    <tr><td>Beta</td><td>2</td></tr>
                  </tbody>
                  <tfoot><tr><td>Total</td><td>3</td></tr></tfoot>
                </table>
                <p><table><tr><td>Inline table in p</td></tr></table></p>
                <div class="table"><div class="row"><div class="cell">Div table</div></div></div>
                </body>
                HTML],
            'metadata variants' => ['kind' => 'html', 'url' => 'https://example.com/meta', 'input' => <<<'HTML'
                <HTML>
                <HEAD>
                <TITLE>  Padded
                Title  </TITLE>
                <TITLE>Second title ignored</TITLE>
                <META NAME="description" CONTENT="First description">
                <META name="description" content="Second description wins">
                <META NAME="keywords" CONTENT="">
                <META property="article:tag" content="rust">
                <META CONTENT="no name" ID="x">
                <META name="twitter:card" content="summary_large_image">
                <LINK REL="CANONICAL" HREF="  https://example.com/canonical  ">
                <LINK REL="stylesheet" HREF="/a.css">
                </HEAD>
                <BODY><P>Body.</P></BODY>
                </HTML>
                HTML],
            'metadata without canonical' => ['kind' => 'html', 'url' => 'https://example.com/nc', 'input' => '<html><head><link rel="canonical" href="   "><meta name="description" content="  padded content  "></head><body><p>x</p></body></html>'],
            'comments and processing instructions' => ['kind' => 'html', 'url' => 'https://example.com/comments', 'input' => <<<'HTML'
                <?xml version="1.0"?>
                <!DOCTYPE html>
                <html><head><title>C</title><!-- head comment --></head>
                <body><!-- body comment --><p>Before<!-- inline -->after</p><?pi content?><p>After</p></body></html>
                HTML],
            'malformed classics' => ['kind' => 'html', 'url' => 'https://example.com/malformed', 'input' => <<<'HTML'
                <html><head><title>Malformed</title>
                <body>
                <p>Unclosed paragraph one
                <p>Unclosed paragraph two
                <div>Div after p
                <ul><li>one<li>two</ul>
                </div>
                <b>bold text</b><p>bold ends before the paragraph</p>
                <span>closed</span></span> stray end tag text
                <br/><br />
                <img src="x.png">
                <p>last
                </body></html>
                HTML],
            'title inside svg is not the title' => ['kind' => 'html', 'url' => 'https://example.com/svgtitle', 'input' => '<body><svg><title>SVG</title></svg><p>No document title.</p></body>'],
            'long article' => ['kind' => 'html', 'url' => 'https://example.com/long', 'input' => <<<'HTML'
                <!DOCTYPE html>
                <html lang="en">
                <head>
                    <title>Async Book: Hello Async</title>
                    <meta name="description" content="An introduction to asynchronous programming in Rust.">
                </head>
                <body>
                <main>
                    <h1>Hello Async!</h1>
                    <p>Concurrency and parallelism are incredibly important topics in computer science, and are also a hot topic in industry today. Computers are gaining more and more cores, yet many programming languages are designed from the perspective of working with only a single core.</p>
                    <p>Rust was designed from day one to be a systems programming language that could handle these topics, and this book is about <em>asynchronous programming</em> in Rust.</p>
                    <h2>What is Async?</h2>
                    <p>Async allows us to write code that <strong>appears</strong> to be blocking, while actually being non-blocking. Under the hood, the compiler transforms the code into a state machine.</p>
                    <ul>
                        <li>Futures are inert: they do nothing unless polled.</li>
                        <li>Async functions return a Future.</li>
                        <li>Runtimes execute futures.</li>
                    </ul>
                    <h2>Advantages</h2>
                    <p>The advantages include increased throughput and fewer threads.</p>
                    <h2>Disadvantages</h2>
                    <p>The disadvantages include a larger binary and stricter <code>Send</code> bounds.</p>
                    <h2>Comparison</h2>
                    <table><tr><td>OS threads</td><td>simple</td><td>large stacks</td></tr><tr><td>Async</td><td>complex</td><td>tiny tasks</td></tr></table>
                    <p>For more, see the <a href="https://rust-lang.github.io/async-book/">Async Book</a>.</p>
                </main>
                </body>
                </html>
                HTML],

            // Markdown ------------------------------------------------------------------
            'markdown outline and sections' => ['kind' => 'markdown', 'title' => 'Title', 'metadata' => ['description' => 'A page'], 'input' => <<<'MD'
                # Title

                Intro

                ## Repeat

                One

                ## Repeat

                Two
                MD],
            'markdown without headings' => ['kind' => 'markdown', 'title' => null, 'metadata' => [], 'input' => "Just some text.\n\nAnd more text.\n"],
            'markdown crlf and trailing whitespace' => ['kind' => 'markdown', 'title' => null, 'metadata' => [], 'input' => "# A\r\n\r\nText with trailing spaces.   \r\n   \r\n## B  ##\r\n\r\nBody\r\n\r\n\r\n\r\nTail\r\n"],
            'markdown heading syntax edge cases' => ['kind' => 'markdown', 'title' => null, 'metadata' => [], 'input' => <<<MD
                #No space
                # Leading space
                ####### Seven hashes
                ##  Extra  spaces  ##
                ###Tab after hashes#
                #
                ##
                ##\x20
                ## Ending with hash#
                ## Hash # in the middle#
                ## Trailing spaces then hash ###\x20\x20\x20
                MD],
            'markdown heading slugs' => ['kind' => 'markdown', 'title' => null, 'metadata' => [], 'input' => <<<'MD'
                ## Ünicode — Ünicode
                ## Ünicode — Ünicode
                # 2024
                # !!!
                # !!!
                # emoji 😀 only
                # Mixed CASE and Punctuation!
                # ---dashes--- and __underscores__
                # Section 1
                # section 1
                # section-1
                # tab	separated
                MD],
            'markdown code fence with hash line' => ['kind' => 'markdown', 'title' => 'Doc', 'metadata' => [], 'input' => "```bash\n# not a heading in a real parser\nls -la\n```\n\n## Real\n\nText"],
            'markdown normalized into fetch sections' => ['kind' => 'markdown', 'title' => 'Remote Page', 'metadata' => ['description' => 'x'], 'input' => "# Remote Page\n\nIntro.\n\n## Remote Section\n\nProvider content.\n\n### Deep Dive\n\nMore.\n"],
            'markdown empty' => ['kind' => 'markdown', 'title' => 'T', 'metadata' => ['a' => 'b'], 'input' => "  \n\t\n"],
            'markdown prelude before first heading' => ['kind' => 'markdown', 'title' => null, 'metadata' => [], 'input' => "Prelude paragraph.\n\n# First\n\nBody one.\n\n# Second\n"],
            'plain text from markdown' => ['kind' => 'plain_text', 'input' => "## Heading\n\n[Link](https://example.com) and `code`"],
            'plain text keeps link text only' => ['kind' => 'plain_text', 'input' => "Read ![alt text](https://example.com/i.png) and ![second](https://example.com/j.png) now.\n\n![only image](x.png)\n\n[Link with [brackets]](https://example.com/a)"],
            'plain text code fences' => ['kind' => 'plain_text', 'input' => "Before\n\n```rust\nfn main() {\n    `inner`\n}\n```\n\nAfter `a` and `b`\n\n```\nno language\n```"],
            'plain text quotes and headings' => ['kind' => 'plain_text', 'input' => "> quoted line\n>another\n\n>   spaced\n\n# H1\n## H2\n###### H6\n####### seven\nNormal # not heading"],
            'plain text html tags and entities' => ['kind' => 'plain_text', 'input' => "A <b>bold</b> word and a &lt;div&gt; and &amp; &quot;quoted&quot; &copy; and a < 5 comparison.\n\nx <em>y</em> z <https://example.com>"],
            'plain text unterminated constructs' => ['kind' => 'plain_text', 'input' => 'An [unclosed link](https://example.com and a `tick and a ``` fence'],
            'plain text collapse whitespace' => ['kind' => 'plain_text', 'input' => "Line one.   \n\n\n\nLine two.\t\tTabbed   words\n \n \n"],
            'plain text empty' => ['kind' => 'plain_text', 'input' => ''],
        ];
    }

    /** Workspace domain policy as a pure host decision. */
    public static function policyHostCases(): array
    {
        $allow = ['web.policy.allowed_domains' => ['example.com']];
        $block = ['web.policy.blocked_domains' => ['Tracker.Example.com']];

        return [
            'no lists allows any host' => ['host' => 'www.example.com', 'allowed' => [], 'blocked' => []],
            'workspace allowlist admits the domain and subdomains' => ['config' => ['web.policy.allowed_domains' => ['example.com', 'Docs.GitHub.com']], 'host' => 'docs.github.com', 'allowed' => [], 'blocked' => []],
            'workspace allowlist rejects other domains' => ['config' => ['web.policy.allowed_domains' => ['example.com']], 'host' => 'notexample.com', 'allowed' => [], 'blocked' => []],
            'request allowlist narrows' => ['host' => 'other.example', 'allowed' => ['allowed.example'], 'blocked' => []],
            'request allowlist admits subdomains' => ['host' => 'sub.allowed.example', 'allowed' => ['allowed.example'], 'blocked' => []],
            'workspace blocklist rejects the domain and subdomains' => ['config' => $block, 'host' => 'deep.tracker.example.com', 'allowed' => [], 'blocked' => []],
            'workspace blocklist rejects the exact domain' => ['config' => $block, 'host' => 'tracker.example.com', 'allowed' => [], 'blocked' => []],
            'workspace blocklist admits other domains' => ['config' => $block, 'host' => 'nottracker.example.com', 'allowed' => [], 'blocked' => []],
            'request blocklist cannot be widened by the request' => ['config' => $allow, 'host' => 'example.com', 'allowed' => [], 'blocked' => ['example.com']],
            'request allowlist cannot widen the workspace allowlist' => ['config' => $allow, 'host' => 'other.example', 'allowed' => ['other.example'], 'blocked' => []],
            'request blocklist blocks' => ['host' => 'ads.example.com', 'allowed' => [], 'blocked' => ['ads.example.com']],
            'combined lists intersect' => [
                'config' => ['web.policy.allowed_domains' => ['example.com'], 'web.policy.blocked_domains' => ['bad.example.com']],
                'host' => 'worse.example.com', 'allowed' => ['example.com', 'good.example.com'], 'blocked' => ['worse.example.com'],
            ],
            'combined lists admit' => [
                'config' => ['web.policy.allowed_domains' => ['example.com'], 'web.policy.blocked_domains' => ['bad.example.com']],
                'host' => 'good.example.com', 'allowed' => ['example.com', 'good.example.com'], 'blocked' => ['worse.example.com'],
            ],
            'combined lists respect the workspace blocklist' => [
                'config' => ['web.policy.allowed_domains' => ['example.com'], 'web.policy.blocked_domains' => ['bad.example.com']],
                'host' => 'bad.example.com', 'allowed' => ['example.com'], 'blocked' => [],
            ],
            'host is lowercased and trimmed' => ['config' => $allow, 'host' => '  ExAmPlE.CoM ', 'allowed' => [], 'blocked' => []],
            'host with a trailing dot does not match' => ['config' => $allow, 'host' => 'example.com.', 'allowed' => [], 'blocked' => []],
            'host with a scheme does not match' => ['config' => $allow, 'host' => 'https://example.com/path', 'allowed' => [], 'blocked' => []],
            'domain entries are normalized' => ['config' => ['web.policy.allowed_domains' => ['https://Docs.Example.com/path', '  ', 42, null, 'OTHER.example.org']], 'host' => 'docs.example.com', 'allowed' => [], 'blocked' => []],
            'blank domain entries are dropped' => ['config' => ['web.policy.blocked_domains' => ['', '  ', 'x']], 'host' => 'example.com', 'allowed' => [], 'blocked' => []],
            'address hosts match exactly' => ['host' => '93.184.216.34', 'allowed' => ['93.184.216.34'], 'blocked' => []],
            'suffix rule is not a prefix rule' => ['host' => 'example.com', 'allowed' => [], 'blocked' => ['ample.com']],
            'empty host with no lists' => ['host' => '', 'allowed' => [], 'blocked' => []],
            'empty host with a workspace allowlist' => ['config' => $allow, 'host' => '', 'allowed' => [], 'blocked' => []],
            'request lists are normalized' => ['host' => 'docs.example.com', 'allowed' => ['HTTPS://Docs.Example.com/'], 'blocked' => ['docs.example.com']],
        ];
    }

    /** Workspace domain policy applied to URLs: host extraction and refusal messages. */
    public static function policyUrlCases(): array
    {
        $urls = [
            'https url' => 'https://www.example.com/page',
            'url with port query and fragment' => 'https://sub.example.com:8440/a?b=c&d=e#frag',
            'http address' => 'http://93.184.216.34/x',
            'default port' => 'https://example.com:80/path',
            'uppercase host' => 'HTTPS://EXAMPLE.COM/',
            'mailto url has no host' => 'mailto:someone@example.com',
            'relative path' => '/relative/path',
            'schemeless is a path' => 'example.com/no-scheme',
            'protocol relative' => '//example.com/protocol-relative',
            'ipv6 literal' => 'https://[2001:db8::1]:8080/',
            'bare ipv6 literal' => 'https://[::1]/',
            'credentials' => 'https://user:pass@blocked.example/x',
            'non http scheme' => 'ftp://files.example.com/f',
            'empty authority' => 'https://',
            'space in host' => 'https://exa mple.com/',
            'javascript url' => "javascript:alert('x')",
            'spaces in path' => 'https://example.com/pa th with spaces',
            'query without path' => 'https://example.com?q=1',
            'fragment without path' => 'https://example.com#frag',
            'empty port' => 'https://example.com:/x',
            'invalid port' => 'https://example.com:abc/x',
            'punycode host' => 'https://xn--bcher-kva.example/w',
            'unicode host' => 'https://bücher.example/w',
            'user only' => 'https://user@example.com/',
            'colon in path' => 'https://example.com/a:b',
            'double slash path' => 'https://example.com//double',
            'backslash' => 'https://example.com\\path',
            'tab and newline inside' => "https://exa\tmple.com/\n",
            'very long path' => 'https://example.com/'.str_repeat('a', 2100),
            'empty' => '',
            'spaces only' => '   ',
        ];

        $cases = [];
        foreach ($urls as $name => $url) {
            $cases[$name] = ['url' => $url, 'allowed' => [], 'blocked' => []];
        }

        $cases['blocked by workspace blocklist'] = ['config' => ['web.policy.blocked_domains' => ['blocked.example']], 'url' => 'https://user:pass@blocked.example/x', 'allowed' => [], 'blocked' => []];
        $cases['outside the workspace allowlist'] = ['config' => ['web.policy.allowed_domains' => ['example.com']], 'url' => 'https://other.org/page', 'allowed' => [], 'blocked' => []];
        $cases['blocked by the request blocklist'] = ['url' => 'https://ads.example.com/x', 'allowed' => [], 'blocked' => ['ads.example.com']];
        $cases['outside the request allowlist'] = ['url' => 'https://other.org/page', 'allowed' => ['allowed.org'], 'blocked' => []];
        $cases['inside both allowlists'] = ['config' => ['web.policy.allowed_domains' => ['example.com', 'allowed.org']], 'url' => 'https://sub.allowed.org/page', 'allowed' => ['allowed.org'], 'blocked' => ['example.com']];
        $cases['blocked host uppercase in list'] = ['config' => ['web.policy.blocked_domains' => ['BLOCKED.example']], 'url' => 'https://Blocked.Example/page', 'allowed' => [], 'blocked' => []];

        return $cases;
    }

    /** Workspace integration settings over the static catalog. */
    public static function credentialCases(): array
    {
        $row = fn (string $integration, bool $enabled, array $config): array => [
            'integration_id' => $integration, 'account_alias' => '', 'is_default' => true, 'enabled' => $enabled, 'config' => $config,
        ];

        return [
            'config only' => ['config' => ['web.providers.tavily.api_key' => 'fallback-key', 'web.providers.tavily.base_url' => 'https://fallback.example'], 'settings' => [], 'provider' => 'tavily'],
            'workspace credential wins' => ['config' => ['web.providers.tavily.api_key' => 'fallback-key'], 'settings' => [$row('web.tavily', true, ['api_key' => 'stored-key', 'base_url' => 'https://stored.example/'])], 'provider' => 'tavily'],
            'disabled setting blocks the config fallback' => ['config' => ['web.providers.tavily.api_key' => 'fallback-key'], 'settings' => [$row('web.tavily', false, ['api_key' => 'stored-key'])], 'provider' => 'tavily'],
            'disabled setting without a key still blocks' => ['config' => ['web.providers.tavily.api_key' => 'fallback-key'], 'settings' => [$row('web.tavily', false, [])], 'provider' => 'tavily'],
            'legacy key spellings in order' => ['settings' => [$row('web.tavily', true, ['bearer_token' => 'bearer-key', 'token' => 'token-key', 'apiKey' => 'camel-key', 'api_key' => 'snake-key'])], 'provider' => 'tavily'],
            'camel key' => ['settings' => [$row('web.tavily', true, ['apiKey' => 'camel-key'])], 'provider' => 'tavily'],
            'token key' => ['settings' => [$row('web.tavily', true, ['token' => 'token-key'])], 'provider' => 'tavily'],
            'bearer token key' => ['settings' => [$row('web.tavily', true, ['bearer_token' => 'bearer-key'])], 'provider' => 'tavily'],
            'blank values fall through' => ['config' => ['web.providers.tavily.api_key' => '  '], 'settings' => [$row('web.tavily', true, ['api_key' => '  ', 'token' => 'token-key'])], 'provider' => 'tavily'],
            'non string values are ignored' => ['config' => ['web.providers.tavily.api_key' => 123], 'settings' => [$row('web.tavily', true, ['api_key' => 123, 'token' => ['x'], 'bearer_token' => false])], 'provider' => 'tavily'],
            'values are trimmed' => ['settings' => [$row('web.tavily', true, ['api_key' => '  padded  '])], 'provider' => 'tavily'],
            'provider id row is consulted after the integration id' => ['config' => ['web.providers.brave.api_key' => 'fallback-key'], 'settings' => [$row('brave', true, ['api_key' => 'provider-row-key'])], 'provider' => 'brave'],
            'integration id row wins over the provider id row' => ['settings' => [$row('brave', true, ['api_key' => 'provider-row-key']), $row('web.brave', true, ['api_key' => 'integration-row-key'])], 'provider' => 'brave'],
            'disabled integration row blocks despite a provider row' => ['settings' => [$row('brave', true, ['api_key' => 'provider-row-key']), $row('web.brave', false, ['api_key' => 'integration-row-key'])], 'provider' => 'brave'],
            'base url from setting' => ['config' => ['web.providers.tavily.base_url' => 'https://fallback.example'], 'settings' => [$row('web.tavily', true, ['base_url' => 'https://custom.example/'])], 'provider' => 'tavily'],
            'legacy url key' => ['settings' => [$row('web.tavily', true, ['url' => 'https://legacy.example'])], 'provider' => 'tavily'],
            'base url falls back to config when the setting has none' => ['config' => ['web.providers.tavily.base_url' => 'https://fallback.example/'], 'settings' => [$row('web.tavily', true, ['api_key' => 'k'])], 'provider' => 'tavily'],
            'searxng needs a base url' => ['settings' => [], 'provider' => 'searxng'],
            'searxng configured by base url' => ['config' => ['web.providers.searxng.base_url' => 'https://search.example/'], 'settings' => [], 'provider' => 'searxng'],
            'searxng configured by a disabled row' => ['config' => ['web.providers.searxng.base_url' => 'https://search.example'], 'settings' => [$row('web.searxng', false, [])], 'provider' => 'searxng'],
            'jina is available without a key' => ['settings' => [], 'provider' => 'jina'],
            'jina with a key and custom urls' => ['settings' => [$row('web.jina', true, ['api_key' => 'jina-key', 'reader_url' => 'https://reader.example', 'search_url' => 'https://search.example'])], 'provider' => 'jina'],
            'zai urls' => ['config' => ['web.providers.zai.api_key' => 'zai-key'], 'settings' => [], 'provider' => 'zai'],
            'zai base url does not answer as remote url' => ['config' => ['web.providers.zai.base_url' => 'https://custom.example/v4'], 'settings' => [], 'provider' => 'zai'],
            'direct is always available' => ['settings' => [], 'provider' => 'direct'],
            'unknown provider is unconfigured' => ['settings' => [], 'provider' => 'nope'],
            'provider name is normalized' => ['config' => ['web.providers.openai_native.api_key' => 'openai-key'], 'settings' => [], 'provider' => 'OpenAI-Native'],
            'disabled row for an unconfigured provider' => ['settings' => [$row('web.parallel', false, ['api_key' => 'off'])], 'provider' => 'parallel'],
        ];
    }

    /** Payloads whose PHP json_encode bytes are hashed into cache keys. */
    public static function cacheKeyCases(): array
    {
        return [
            'search defaults' => ['capability' => 'search', 'provider' => 'tavily', 'payload' => ['query' => 'laravel queues', 'provider' => null, 'maxResults' => 8, 'allowedDomains' => [], 'blockedDomains' => [], 'searchDepth' => 'basic', 'includeSnippets' => true, 'includeAnswer' => false, 'mode' => null, 'country' => null, 'language' => null, 'recency' => null, 'timeoutSeconds' => null, 'outputLimitChars' => 60000], 'workspace_id' => '00000000-0000-0000-0000-000000000001'],
            'fetch defaults' => ['capability' => 'fetch', 'provider' => 'direct', 'payload' => ['url' => 'https://example.com/page', 'provider' => null, 'format' => 'markdown', 'timeoutSeconds' => null, 'strategy' => 'auto', 'outputLimitChars' => 100000], 'workspace_id' => '00000000-0000-0000-0000-000000000001'],
            'global workspace' => ['capability' => 'search', 'provider' => 'exa', 'payload' => ['query' => 'same query'], 'workspace_id' => null],
            'other workspace' => ['capability' => 'search', 'provider' => 'exa', 'payload' => ['query' => 'same query'], 'workspace_id' => '00000000-0000-0000-0000-000000000002'],
            'unicode slashes and quotes' => ['capability' => 'search', 'provider' => 'brave', 'payload' => ['query' => 'héllo/wörld "q" & <x> 😀 – nbsp'], 'workspace_id' => 'ws'],
            'control characters' => ['capability' => 'search', 'provider' => 'brave', 'payload' => ['query' => "line1\nline2\ttab\\back\"quote\x00nul\x1besc\x7fdel\xc2\xa0nbsp"], 'workspace_id' => 'ws'],
            'lists and booleans' => ['capability' => 'search', 'provider' => 'tavily', 'payload' => ['allowedDomains' => ['a.example', 'b.example'], 'blockedDomains' => [], 'includeSnippets' => false, 'includeAnswer' => true, 'timeoutSeconds' => 120], 'workspace_id' => 'ws'],
            'html entities in payload' => ['capability' => 'fetch', 'provider' => 'jina', 'payload' => ['url' => 'https://example.com/?a=1&amp;b=2&lt;3'], 'workspace_id' => 'ws'],
        ];
    }

    /** Provider selection, fallback, cache, usage recording and domain filtering. */
    public static function managerCases(): array
    {
        $keys = self::providerKeys();
        $external = ['web.fetch.allow_external' => true];
        $guide = ['url' => 'https://example.com/guide', 'status' => 200, 'headers' => ['Content-Type' => 'text/html'], 'asset' => 'guide_page'];
        $tavilyOk = self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
            {"query":"fallback search","results":[{"title":"Tracker Result","url":"https://tracker.example.com/a","content":"Tracked.","score":0.9},{"title":"Exa Result","url":"https://example.com/result","content":"Fallback result.","score":0.8},{"title":"Third","url":"https://example.org/third","content":"Third snippet."}],"response_time":1.0}
            JSON);
        $exaOk = self::jsonResponse('https://api.exa.ai/search', <<<'JSON'
            {"requestId":"r1","results":[{"title":"Exa Result","url":"https://example.com/result","text":"Fallback result.","score":0.8}],"costDollars":{"total":0.005}}
            JSON);
        $down = fn (string $url): array => self::jsonResponse($url, '{"detail":{"error":"down"}}', 500);
        $extract = self::jsonResponse('https://api.tavily.com/extract', <<<'JSON'
            {"results":[{"url":"https://example.com/page","title":"Remote Page","raw_content":"# Remote Page\n\nIntro.\n\n## Remote Section\n\nProvider content.\n"}],"failed_results":[]}
            JSON);
        $jinaPage = self::response('https://r.jina.ai/*', "Title: Guide\nURL Source: https://example.com/guide\nMarkdown Content:\n\nGuide\n=====\n\nJina reader content.", 200, ['Content-Type' => 'text/plain']);

        return [
            'search default provider succeeds' => [
                'action' => 'search', 'config' => $keys + ['web.search.default_provider' => 'tavily'],
                'request' => ['query' => 'fallback search'],
                'responses' => [$tavilyOk],
            ],
            'search fallback after http 500' => [
                'action' => 'search', 'config' => $keys + ['web.search.default_provider' => 'tavily', 'web.search.fallback_providers' => ['exa']],
                'request' => ['query' => 'fallback search'],
                'responses' => [$down('https://api.tavily.com/search'), $exaOk],
            ],
            'search fallback after an unconfigured provider' => [
                'action' => 'search', 'config' => ['web.search.default_provider' => 'brave', 'web.search.fallback_providers' => ['tavily'], 'web.providers.tavily.api_key' => 'tavily-key'],
                'request' => ['query' => 'fallback search'],
                'responses' => [$tavilyOk],
            ],
            'search every provider fails' => [
                'action' => 'search', 'config' => $keys + ['web.search.fallback_providers' => ['exa', 'brave']],
                'request' => ['query' => 'everything down'],
                'responses' => [$down('https://api.tavily.com/search'), $down('https://api.exa.ai/search'), $down('https://api.search.brave.com/res/v1/web/search*')],
            ],
            'search cache hit on repeat' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => 'cached search', 'noCache' => false], 'responses' => [$tavilyOk], 'repeat' => 2,
            ],
            'search no cache bypasses the cache' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => 'uncached search', 'noCache' => true], 'responses' => array_fill(0, 2, $tavilyOk), 'repeat' => 2,
            ],
            'search cache disabled' => [
                'action' => 'search', 'config' => $keys + ['web.cache.enabled' => false], 'request' => ['query' => 'uncached search'], 'responses' => array_fill(0, 2, $tavilyOk), 'repeat' => 2,
            ],
            'search cache ttl from the workspace' => [
                'action' => 'search', 'config' => $keys + ['web.cache.ttl_seconds' => 300], 'workspace_settings' => ['web_cache_ttl_seconds' => '120'], 'request' => ['query' => 'ttl search'], 'responses' => [$tavilyOk],
            ],
            'search workspace blocklist filters results' => [
                'action' => 'search', 'config' => $keys, 'workspace_settings' => ['web_blocked_domains' => ['Tracker.Example.com']], 'request' => ['query' => 'filtered search'], 'responses' => [$tavilyOk],
            ],
            'search request allowlist filters results' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => 'filtered search', 'allowedDomains' => ['example.com']], 'responses' => [$tavilyOk],
            ],
            'search max results caps after filtering' => [
                'action' => 'search', 'config' => $keys, 'workspace_settings' => ['web_blocked_domains' => ['tracker.example.com']], 'request' => ['query' => 'capped search', 'maxResults' => 1], 'responses' => [$tavilyOk],
            ],
            'search explicit provider only' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => 'fallback search', 'provider' => 'Exa'], 'responses' => [$exaOk],
            ],
            'search explicit provider fails without fallback' => [
                'action' => 'search', 'config' => $keys + ['web.search.fallback_providers' => ['tavily']], 'request' => ['query' => 'x', 'provider' => 'exa'], 'responses' => [$down('https://api.exa.ai/search')],
            ],
            'search unknown provider' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => 'x', 'provider' => 'nope'], 'responses' => [],
            ],
            'search default provider from workspace settings' => [
                'action' => 'search', 'config' => $keys, 'workspace_settings' => ['web_search_default_provider' => 'exa'], 'request' => ['query' => 'fallback search'], 'responses' => [$exaOk],
            ],
            'search empty query' => [
                'action' => 'search', 'config' => $keys, 'request' => ['query' => '   '], 'responses' => [],
            ],
            'fetch direct by default' => [
                'action' => 'fetch', 'request' => ['url' => 'https://example.com/guide'], 'responses' => [$guide],
            ],
            'fetch fallback to jina after a transient direct failure' => [
                'action' => 'fetch', 'config' => $external + ['web.providers.jina.api_key' => 'jina-key'], 'request' => ['url' => 'https://example.com/guide'],
                'responses' => [self::response('https://example.com/guide', 'oops', 500, ['Content-Type' => 'text/plain']), $jinaPage],
            ],
            'fetch permanent direct failure does not fall back' => [
                'action' => 'fetch', 'config' => $external, 'request' => ['url' => 'https://example.com/guide'],
                'responses' => [self::response('https://example.com/guide', 'Not Found', 404, ['Content-Type' => 'text/html'])],
            ],
            'fetch external providers are disabled' => [
                'action' => 'fetch', 'request' => ['url' => 'https://example.com/guide', 'provider' => 'jina'], 'responses' => [],
            ],
            'fetch policy blocks the url before any provider' => [
                'action' => 'fetch', 'workspace_settings' => ['web_allowed_domains' => ['allowed.example']], 'request' => ['url' => 'https://blocked.example/page'], 'responses' => [],
            ],
            'fetch final url outside the workspace allowlist' => [
                'action' => 'fetch', 'config' => $external + $keys + ['web.policy.allowed_domains' => ['example.com']], 'request' => ['url' => 'https://example.com/page', 'provider' => 'tavily'],
                'responses' => [self::jsonResponse('https://api.tavily.com/extract', '{"results":[{"url":"https://elsewhere.example/page","raw_content":"Content."}]}')],
            ],
            'fetch provider only strategy' => [
                'action' => 'fetch', 'config' => $external + ['web.providers.jina.api_key' => 'jina-key'], 'request' => ['url' => 'https://example.com/guide', 'strategy' => 'provider_only'], 'responses' => [$jinaPage],
            ],
            'fetch direct only strategy' => [
                'action' => 'fetch', 'config' => $external, 'request' => ['url' => 'https://example.com/guide', 'strategy' => 'direct_only'], 'responses' => [$guide],
            ],
            'fetch cache hit on repeat' => [
                'action' => 'fetch', 'request' => ['url' => 'https://example.com/guide'], 'responses' => [$guide], 'repeat' => 2,
            ],
            'fetch default provider from workspace settings' => [
                'action' => 'fetch', 'config' => $external + $keys, 'workspace_settings' => ['web_fetch_default_provider' => 'exa'], 'request' => ['url' => 'https://example.com/article'],
                'responses' => [self::jsonResponse('https://api.exa.ai/contents', '{"results":[{"title":"Exa Page","url":"https://example.com/article","text":"Exa content."}]}')],
            ],
            'fetch fallback providers setting that is not a list is ignored' => [
                'action' => 'fetch', 'config' => $external, 'workspace_settings' => ['web_fetch_fallback_providers' => 'jina'], 'request' => ['url' => 'https://example.com/guide'],
                'responses' => [self::response('https://example.com/guide', 'oops', 500, ['Content-Type' => 'text/plain'])],
            ],
            'fetch provider markdown is normalized into sections' => [
                'action' => 'fetch', 'config' => $external + $keys, 'request' => ['url' => 'https://example.com/page', 'provider' => 'tavily'], 'responses' => [$extract],
            ],
            'fetch unknown provider' => [
                'action' => 'fetch', 'request' => ['url' => 'https://example.com/page', 'provider' => 'nope'], 'responses' => [],
            ],
            'fetch empty url' => [
                'action' => 'fetch', 'request' => ['url' => '  '], 'responses' => [],
            ],
            'fetch direct byte limit from the workspace' => [
                'action' => 'fetch', 'workspace_settings' => ['web_fetch_max_bytes' => 10], 'request' => ['url' => 'https://example.com/guide'], 'responses' => [$guide],
            ],
        ];
    }

    /** The agent-facing web_search and web_fetch tools. */
    public static function toolCases(): array
    {
        $keys = self::providerKeys();
        $external = ['web.fetch.allow_external' => true];
        $guide = ['url' => 'https://example.com/guide', 'status' => 200, 'headers' => ['Content-Type' => 'text/html'], 'asset' => 'guide_page'];
        $tavilySearch = self::jsonResponse('https://api.tavily.com/search', <<<'JSON'
            {"query":"Laravel queues","answer":"Laravel queues process jobs.","results":[{"title":"Queues - Laravel","url":"https://laravel.com/docs/12.x/queues","content":"Queue batching documentation.","score":0.9,"published_date":"Tue, 11 Mar 2025 17:00:00 GMT"},{"title":"Horizon - Laravel","url":"https://laravel.com/docs/12.x/horizon","content":"  Horizon dashboard docs.  ","score":0.75},{"title":"Tracker","url":"https://tracker.example.com/x","content":"Tracked.","score":0.1}],"response_time":0.8}
            JSON);
        $extract = self::jsonResponse('https://api.tavily.com/extract', <<<'JSON'
            {"results":[{"url":"https://example.com/remote","title":"Remote Page","raw_content":"# Remote Page\n\nIntro paragraph that is long enough to be sliced when the maximum is small. It keeps going and going to exceed the limit.\n\n## Remote Section\n\nProvider content with **bold** text and `code`.\n"}],"failed_results":[]}
            JSON);

        return [
            'search tool formats results' => [
                'tool' => 'web_search', 'config' => $keys, 'input' => ['query' => 'Laravel queues', 'include_answer' => true], 'responses' => [$tavilySearch],
            ],
            'search tool workspace domain filter' => [
                'tool' => 'web_search', 'config' => $keys, 'workspace_settings' => ['web_blocked_domains' => ['tracker.example.com']], 'input' => ['query' => 'Laravel queues'], 'responses' => [$tavilySearch],
            ],
            'search tool input coercion' => [
                'tool' => 'web_search', 'config' => $keys, 'workspace_settings' => ['web_search_max_results' => '2', 'web_country' => 'us'],
                'input' => ['query' => '  Laravel queues  ', 'max_results' => '5', 'include_snippets' => 'no', 'include_answer' => 'yes', 'provider' => 42, 'allowed_domains' => ['https://Laravel.com/', 'docs.laravel.com', 'laravel.com', 7, 'x'], 'blocked_domains' => 'not-a-list', 'search_depth' => 'weird', 'mode' => '  ', 'timeout_seconds' => '900', 'output_limit_chars' => 1.9, 'no_cache' => '1', 'recency' => true],
                'responses' => [$tavilySearch],
            ],
            'search tool empty query' => [
                'tool' => 'web_search', 'config' => $keys, 'input' => ['query' => '   '], 'responses' => [],
            ],
            'search tool provider failure' => [
                'tool' => 'web_search', 'config' => $keys, 'input' => ['query' => 'down'], 'responses' => [self::jsonResponse('https://api.tavily.com/search', '{"detail":{"error":"down"}}', 500)],
            ],
            'fetch tool outline mode' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'outline'], 'responses' => [$guide],
            ],
            'fetch tool metadata mode' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'metadata'], 'responses' => [$guide],
            ],
            'fetch tool main mode' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide'], 'responses' => [$guide],
            ],
            'fetch tool main mode with flags off' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'include_metadata' => false, 'include_outline' => false], 'responses' => [$guide],
            ],
            'fetch tool section mode truncated' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'section_id' => 'deep-dive', 'max_chars' => 120], 'responses' => [$guide],
            ],
            'fetch tool chunk continuation' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'section_id' => 'deep-dive', 'max_chars' => 120], 'continuation' => ['mode' => 'chunk'], 'responses' => [$guide], 'repeat' => 2,
            ],
            'fetch tool main mode chunk continuation' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'max_chars' => 100], 'continuation' => ['mode' => 'chunk'], 'responses' => [$guide], 'repeat' => 2,
            ],
            'fetch tool chunk continuation past the end' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'section_id' => 'intro', 'max_chars' => 5], 'continuation' => ['mode' => 'chunk'], 'responses' => [$guide], 'repeat' => 2,
            ],
            'fetch tool section by heading' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'heading' => '  deep DIVE  '], 'responses' => [$guide],
            ],
            'fetch tool section by slug of the requested id' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'section_id' => 'Deep Dive!'], 'responses' => [$guide],
            ],
            'fetch tool section not found' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section', 'section_id' => 'missing'], 'responses' => [$guide],
            ],
            'fetch tool section without id or heading' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'section'], 'responses' => [$guide],
            ],
            'fetch tool match mode' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'match', 'match' => 'IMPORTANT details'], 'responses' => [$guide],
            ],
            'fetch tool match mode across sections' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'match', 'match' => 'e'], 'responses' => [$guide],
            ],
            'fetch tool match mode without a phrase' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'match', 'match' => '  '], 'responses' => [$guide],
            ],
            'fetch tool match mode without a hit' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'match', 'match' => 'nowhere'], 'responses' => [$guide],
            ],
            'fetch tool chunk mode without a token' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'chunk'], 'responses' => [$guide],
            ],
            'fetch tool chunk mode with an invalid token' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'chunk', 'chunk_token' => 'garbage'], 'responses' => [$guide],
            ],
            'fetch tool chunk token pointing at an unknown section' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'chunk', 'chunk_token' => rtrim(strtr(base64_encode(json_encode(['source' => 'section:gone', 'offset' => 10], JSON_THROW_ON_ERROR)), '+/', '-_'), '=')], 'responses' => [$guide],
            ],
            'fetch tool chunk token pointing at a match' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'chunk', 'chunk_token' => rtrim(strtr(base64_encode(json_encode(['source' => 'match:Summary', 'offset' => 0], JSON_THROW_ON_ERROR)), '+/', '-_'), '=')], 'responses' => [$guide],
            ],
            'fetch tool chunk token with a bogus offset' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'chunk', 'chunk_token' => rtrim(strtr(base64_encode(json_encode(['source' => 'content', 'offset' => -40], JSON_THROW_ON_ERROR)), '+/', '-_'), '=')], 'responses' => [$guide],
            ],
            'fetch tool text format' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'format' => 'text'], 'responses' => [$guide],
            ],
            'fetch tool html format' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'format' => 'html', 'max_chars' => 300], 'responses' => [$guide],
            ],
            'fetch tool unknown mode falls back to content' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'summary'], 'responses' => [$guide],
            ],
            'fetch tool provider with allow external' => [
                'tool' => 'web_fetch', 'config' => $external + $keys, 'input' => ['url' => 'https://example.com/remote', 'provider' => 'tavily'], 'responses' => [$extract],
            ],
            'fetch tool provider section mode' => [
                'tool' => 'web_fetch', 'config' => $external + $keys, 'input' => ['url' => 'https://example.com/remote', 'provider' => 'tavily', 'mode' => 'section', 'section_id' => 'remote-section'], 'responses' => [$extract],
            ],
            'fetch tool external provider disabled' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/page', 'provider' => 'jina'], 'responses' => [],
            ],
            'fetch tool policy blocked url' => [
                'tool' => 'web_fetch', 'workspace_settings' => ['web_allowed_domains' => ['allowed.example']], 'input' => ['url' => 'https://blocked.example/page'], 'responses' => [],
            ],
            'fetch tool direct failure' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/missing'], 'responses' => [self::response('https://example.com/missing', 'Not Found', 404, ['Content-Type' => 'text/html'])],
            ],
            'fetch tool unsupported content type' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/data.json'], 'responses' => [self::response('https://example.com/data.json', '{"ok":true}', 200, ['Content-Type' => 'application/json'])],
            ],
            'fetch tool plain text page' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/readme.txt', 'format' => 'text'], 'responses' => [self::response('https://example.com/readme.txt', "  # Not a heading marker\n\nTitle: **Read** me `now` [link](https://example.com)  \n", 200, ['Content-Type' => 'text/plain'])],
            ],
            'fetch tool cache hit repeats output' => [
                'tool' => 'web_fetch', 'input' => ['url' => 'https://example.com/guide', 'mode' => 'metadata'], 'responses' => [$guide], 'repeat' => 2,
            ],
            'fetch tool input coercion' => [
                'tool' => 'web_fetch', 'workspace_settings' => ['web_fetch_max_chars' => '40'],
                'input' => ['url' => '  https://example.com/guide  ', 'provider' => '  ', 'mode' => 7, 'format' => 'markdown', 'max_chars' => '50', 'summarize' => 'true', 'prompt' => '  ', 'timeout_seconds' => 999, 'strategy' => 'auto', 'include_metadata' => 'false', 'include_outline' => 'off', 'output_limit_chars' => 'abc', 'no_cache' => '0'],
                'responses' => [$guide],
            ],
            'fetch tool empty url' => [
                'tool' => 'web_fetch', 'input' => [], 'responses' => [],
            ],
        ];
    }

    /** Strings passed through html_entity_decode with ENT_QUOTES | ENT_HTML5. */
    public static function entityInputs(): array
    {
        return [
            '&amp', '&ampx', '&amp;x', '&amp;', '&ampamp;', '&amp;amp;', '&copy', '&copy 2024', '&copy;', '&COPY;', '&Amp;', '&nbsp', '&nbsp;', '&Aacute &acE', '&notin;', '&notit;', '&not', '&notinvariant;', '&notinvar;', '&notinvariant;',
            '&lt&gt', '&lt&gt;', '&lrm;', '&Tab;', '&NewLine;', '&colon;', '&colon', '&lbrace;', '&verbar;', '&sol;', '&bsol;', '&quest;', '&num;', '&fjlig;', '&ThickSpace;', '&NotEqualTilde;', '&NotCupCap;', '&CounterClockwiseContourIntegral;',
            '&#0;', '&#1;', '&#8;', '&#9;', '&#10;', '&#11;', '&#12;', '&#13;', '&#14;', '&#31;', '&#32;', '&#33;', '&#65;', '&#126;', '&#127;', '&#160;', '&#55296;', '&#57343;', '&#57344;', '&#64975;', '&#64976;', '&#65533;', '&#65534;', '&#65535;', '&#65536;', '&#1114110;', '&#1114111;', '&#1114112;', '&#x41;', '&#X41;', '&#x000041;', '&#x1F600;', '&#128512;', '&#039;', '&#x27;', '&#39', '&#x27', '&#38;', '&#38', '&#38#38;', '&#0x41;', '&#x0g;', '&#x;', '&#x ;', '&#+65;', '&#-65;', '&# 65;', '&#65 ;', '&#65;;', '&#&#65;', '&#xD800;', '&#x110000;', '&#9999999999999999999;', '&#1234567;', '&#80;', '&#x80;', '&#x9f;', '&#xFFFE;', '&#xFFFF;', '&#x1FFFE;', '&#xFDD0;', '&#xFDEF;', '&#xFDFF;', '&#xE000;', '&#xD7FF;', '&#10FFFF;', '&#xFFFD;',
            'a & b', 'AT&T', '&#x26;#38;', '&amp;#38;', 'x &amp y', '&qout;', '&unknown;', '&"quote"', "&'apos'", 'a&amp;b&lt;c&gt;d&quot;e&#039;f', '&macr;', '&micro;', '&micro', '&int;', '&Sequence;', '&apos;', '&QUOT;', '&LT;', '&GT;', '&REG;', '&AMP;', '&AElig;', '&aelig;',
            'AT&T <b>bold</b> &copy; 2026 &mdash; café &hellip;', '&nbsp;x&nbsp;', '&NotAnEntity; &amp; &lt', '', '&', ';', ' &#65', '&#6', '&#65', 'abc&#65', '&&amp;;', '&&amp;', ';&amp;', '&amp;&amp;', '&amp&#65;', '&#65&#66;', '&#65;&#66;',
        ];
    }

    /** Byte strings passed through mb_convert_encoding from UTF-8 to UTF-8. */
    public static function utf8Inputs(): array
    {
        return [
            'c328', 'e282', 'e28241', 'f09f98', '80', 'bf', 'c3a9', 'c3', 'c3c3a9', 'eda080', 'f4908080', 'f888808080', 'fe', 'ff', 'c080', 'e08080', 'f0808080', 'c2', 'c2c2a0', 'e280', 'e2809e', '61c32862', '41f09f988042',
            'f09f98f09f9880', 'f09ff09f9880', 'f0f09f9880', 'e080', 'e0a0', 'e180', 'e180c2a9', 'f18080c2a9', 'f180c2a9', 'f1c2a9', 'f09f9880c2', 'efbfbd', 'efbf', 'efbfc3a9', 'dfbf', 'df', 'dfc2a9', 'c2a9c2', 'c2a9a0', '00', '7f', 'f5808080', 'f7bfbfbf', 'c1bf', 'e0a080', 'ed9fbf', 'ee8080', 'efbfbf', 'f48fbfbf', 'f4900000', 'f0908080', 'f08f8080', 'e19f80', 'e180bf', 'e2', 'e282ac', 'e282ac20e282ac',
        ];
    }

    /** Strings passed through strip_tags. */
    public static function stripTagsInputs(): array
    {
        return [
            'a <b>bold</b> c', 'a < b > c', '1 < 2 and 3 > 2', 'x <3 y', '<a href="a>b">t</a>', "<a href='a>b'>t</a>", '<!-- comment -->after', '<!-- a -- b --> c', '<!doctype html>x', '<?php echo 1; ?>y',
            'a<<b>>c', 'a<b<c>d', '<img src=x onerror=alert(1)>t', 'text < 5', 'text <5', '5 > 3', 'x</ p>y', '<div class="a" data-x=\'b\'>c</div>', '< br>', "<\nbr>", "<a\nhref=\"x\">y</a>", 'a <!-- x --> b <!-- y --> c',
            '<!-->', '<!--->', '<!---->', '<![CDATA[x]]>y', '</>', '<>', '< >', '<  >', 'a <!--> b', '<script>x</script>y', 'x <em>y</em> z', '<https://example.com>', 'a<b>bold<i>both</b>i</i>', '<p>a<p>b', 'a </ b> c',
            '<a href="x" >y</a>', '&lt;b&gt;', 'x <y> z', 'x < y > z', 'x <y z> w', '<y/>z', "<y\n/>z", "<y\t>z", '<!x>y', '<?x?>y', '<%x%>y', '<p>Title</p>\n<p>Body &amp; more</p>', '<em>Important</em>: <code>x &lt; y</code>', 'if (a<b) { }',
            '<a href="x" title="y">t</a', '<span class="a" data-x="b>c">d</span>', '<!-- unterminated comment', 'a <!--> b', '<?xml version="1.0"?><p>x</p>', '<?xml-stylesheet href="a"?><p>y</p>', '<!DOCTYPE html><html><body><p>z</p></body></html>',
            '<p>a</p >', '<p/ >', '<p />', '<i>a</ i>b', 'a <b', '<b', '<!-- a --!> b --> c', '<!- x -->y', '<!--x', 'x<!---->y', 'a<!b>c', 'a<!!>b', '<![CDATA[x', '<![CDATA[]]>x', 'a?>b', 'x?>y', '<?x > y?>z',
        ];
    }

    /** Decimal spellings parsed as floats, then printed by PHP. */
    public static function floatInputs(): array
    {
        return [
            '0.0', '-0.0', '1.0', '-1.0', '10.0', '100.0', '1e14', '1e15', '1e16', '1e17', '1e21', '1e22', '1e23', '1e25', '1e300', '1.7976931348623157e308', '5e-324', '1e-4', '1e-5', '0.00001', '0.0001', '0.00002',
            '0.1', '0.2', '0.3', '0.30000000000000004', '0.9', '0.81025416', '0.8723145', '1.5', '2.5', '120.5', '123456789.123456789', '1234567890.12345', '123456789012345.6', '0.0001234567890123456', '1.23456789012345e-10',
            '3.14159265358979', '3.141592653589793', '2.718281828459045', '1.0000000000000002', '9007199254740993.0', '1e-7', '1.5e-7', '1.5e300', '1.2345678901234e-5', '1234567.89123456', '0.5e-3', '99999999999999.0', '999999999999999.0',
            '0.1234567890123456789', '1234567890123456789.0', '12345678901234567890.0', '1e18', '1e19', '1e20', '6.02214076e23', '1.602176634e-19', '0.1e-3', '1000000.0', '0.000001', '0.0000001', '12300.0', '100000.0', '99999.0', '0.05', '0.15', '0.25', '0.35',
            '123456789012.4567', '123456789012345.5', '1.125', '2.0625', '100000000000000.0', '12345678901234.5678', '1e-3', '999.99999999999999', '0.001', '1234567.0', '12345678.0', '123456789.0', '1234567890.0', '12345678901.0', '123456789012.0', '1234567890123.0', '12345678901234.0', '123456789012345.0',
        ];
    }

    /** PHP values and the json_encode flags the runtime uses. */
    public static function jsonInputs(): array
    {
        $search = ['query' => "a/b c \"q\" \\ 'z' \n\t\r\n\x00\x1f\x7f é😀 – & < >", 'max_results' => 8, 'include_answer' => false, 'include_raw_content' => false, 'include_domains' => ['a.example', 'b.example'], 'exclude_domains' => [], 'topic' => 'general', 'country' => null, 'x' => ['p' => "q\"z\n", 'u' => 'é😀', 'n' => 1.5, 'e' => 'a&b=c d']];

        return [
            'tavily body' => [$search, 0],
            'scalars' => [[1, 1.0, 0.5, -3, 0, true, false, null, '1', '1.0', '0.9', 1e25, 1e-5, 0.30000000000000004, 9007199254740993, -9223372036854775808, '中文', '/slash/', "line\nbreak\ttab\x08\f\x1b", 'key: value {x} [y]'], JSON_UNESCAPED_UNICODE],
            'empty structures' => [[[], (object) [], ['a' => []], [], 'list' => [1, 2], 'map' => ['b' => 1, 'a' => 2], '0' => 'zero', '1' => 'one'], JSON_UNESCAPED_UNICODE],
            'unicode escapes' => [['é', '😀', '中', '', '', "a\x00b\x01c\x1fd\x7f", 'ü', 'ß', 'İ', '𝄞'], 0],
            'slashes' => [['https://example.com/a/b', 'a/b', '</script>', '/'], 0],
            'pretty response' => [['provider' => 'tavily', 'query' => 'q', 'answer' => null, 'results' => [['title' => 'Queues - Laravel', 'url' => 'https://laravel.com/docs/12.x/queues', 'snippet' => 'Queue batching documentation.', 'score' => 0.9, 'published_at' => 'Tue, 11 Mar 2025 17:00:00 GMT', 'source' => 'laravel.com', 'content' => null, 'metadata' => ['raw_content_available' => false]], ['title' => 'x', 'url' => 'https://example.com/x', 'snippet' => '', 'score' => null, 'published_at' => null, 'source' => 'example.com', 'content' => null, 'metadata' => []]], 'metadata' => ['raw' => ['query' => ['original' => 'q'], 'web' => ['results' => []], 'cost' => 0.005, 'big' => 9007199254740993]], 'cache_hit' => false], JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES],
            'pretty nested and empty' => [['a' => [], 'b' => [[]], 'c' => ['d' => (object) []], 'd' => [[]], 'e' => [1, [2, [3]]], 'f' => ['g' => ['h' => 'i']]], JSON_PRETTY_PRINT],
            'pretty scalars and sections' => [['full' => "# Title\n\nBody", 'intro' => 'Text'], JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES],
            'key order and numeric keys' => [['b' => 1, 'a' => 2, '1' => 'x', '0' => 'y', '2' => 'z'], JSON_UNESCAPED_UNICODE],
            'deep nesting' => [['a' => ['b' => ['c' => ['d' => ['e' => ['f' => ['g' => 'h']]]]]]], JSON_PRETTY_PRINT],
        ];
    }

    /** URLs passed through parse_url host extraction and FILTER_VALIDATE_URL. */
    public static function urlInputs(): array
    {
        return [
            'https://example.com/', 'http://example.com:8080/path?x=1#f', 'https://user:pass@example.com/', 'https://example.com:8080;params/x', 'https://[::1]/', 'https://[2001:db8::1]:443/x', 'HTTPS://EXAMPLE.COM/', 'https://example.com./',
            'mailto:someone@example.com', 'tel:+1-555', 'ftp://files.example.com/f', '//example.com/x', '/relative', 'relative', 'example.com/x', 'http://localhost:80/test', 'https:///nohost', 'https://', 'http://',
            'https://example.com/pa th', "https://example.com/x\tnew", 'https://exa mple.com/', 'https://example.com:abc/', 'https://example.com:99999/', 'https://example.com:/x', 'https://example.com:0/',
            'https://xn--bcher-kva.example/', 'https://bücher.example/', 'https://example.com?q=1', 'https://example.com#f', 'https://example.com?a=b/c', 'https://example.com/a/b/../c',
            "javascript:alert('x')", 'data:text/plain,hello', 'file:///etc/passwd', 'https://example.com\\x', 'https://[fe80::1%25eth0]/', 'https://example.com:8080/', 'https://:pass@example.com/',
            'https://example..com/', 'https://-example.com/', 'https://example.com:8080:907/', 'https://user@example.com', 'https://user:@example.com', 'https://@example.com', 'https://192.168.0.1/', 'https://1.2.3.4:80/',
            'https://example.com/%C3%A9?%20=%2F', 'https://example.com/é', 'https://例え.テスト/', 'https://example.com/'.str_repeat('a', 2100), 'http://169.254.169.254/latest/meta-data', 'https://example.com:443',
        ];
    }

    /** Flat and nested parameters passed through http_build_query. */
    public static function queryInputs(): array
    {
        return [
            'brave basic' => ['q' => 'rust async', 'count' => 8],
            'reserved characters' => ['q' => 'a b&c=d/e?f=g#h"i\'j+k~l,m.n-o_p:q;r@s%t*u(v)w[x]y{z}|\\^`', 'count' => 1],
            'unicode' => ['q' => 'nachhaltige Energie – 経済 100%', 'freshness' => 'pw'],
            'empty and null' => ['q' => 'x', 'country' => null, 'search_lang' => ''],
            'booleans and numbers' => ['a' => true, 'b' => false, 'c' => 0, 'd' => -5, 'e' => 1.5, 'f' => 1.0],
            'nested' => ['a' => ['b' => 'c', 'd' => ['e' => 'f']], 'g' => ['h', 'i'], 'j' => []],
            'spaces in keys' => ['a b' => 'c d', 'e[f]' => 'g'],
            'numeric keys' => ['a' => [3 => 'c', 1 => 'a'], 5 => 'five', '0' => 'zero'],
        ];
    }

    /** Strings passed through rawurlencode. */
    public static function rawUrlInputs(): array
    {
        return ['rust async runtime / tokio vs smol', 'a b&c=d/e?f=g#h"i\'j+k~l,m.n-o_p:q;r@s%t*u(v)w[x]y{z}|\\^`', 'nachhaltige Energie – 経済', "line\nbreak\ttab", '', 'é😀', '100%'];
    }

    /** Scalars passed through (string) casting and is_numeric. */
    public static function castInputs(): array
    {
        return ['42', 42, 42.0, 1.5, -0.0, 1e25, 0.9, true, false, 'true', '0.5', '.5', '5.', ' 12', '12 ', '1e2', '1E-2', '0x1A', '1,5', '', 'abc', '12abc', '1.9', '-3', '+7', '1e999', '-1e999', '1e-999', '9223372036854775807', '9223372036854775808', '-9223372036854775809', '0.1', '0.30000000000000004', '1_000', '0b101', '077', '∞', '１２'];
    }
}
