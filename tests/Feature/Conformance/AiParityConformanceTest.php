<?php

namespace Tests\Feature\Conformance;

use App\Ai\Gateways\CachingTextGateway;
use App\Ai\Gateways\PromptCachePolicy;
use App\Ai\Prompting\SystemPromptBag;
use App\Ai\TextGeneration\MergedTextGenerationOptions;
use App\Domain\Ai\Catalog\AiCatalog;
use App\Domain\Ai\Usage\CostCalculator;
use Closure;
use Generator;
use Illuminate\Contracts\Events\Dispatcher;
use Illuminate\Contracts\JsonSchema\JsonSchema;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\Http;
use Laravel\Ai\Contracts\Gateway\TextGateway;
use Laravel\Ai\Contracts\Providers\TextProvider;
use Laravel\Ai\Contracts\Tool;
use Laravel\Ai\Gateway\Anthropic\AnthropicGateway;
use Laravel\Ai\Gateway\OpenAi\OpenAiGateway;
use Laravel\Ai\Gateway\TextGenerationOptions;
use Laravel\Ai\Messages\AssistantMessage;
use Laravel\Ai\Messages\UserMessage;
use Laravel\Ai\Providers\OpenAiProvider;
use Laravel\Ai\Responses\Data\Meta;
use Laravel\Ai\Responses\Data\Usage;
use Laravel\Ai\Responses\TextResponse;
use Laravel\Ai\Tools\Request;
use Tests\TestCase;

/**
 * Records the PHP cost ledger and prompt-cache decoration that the Rust transport
 * must reproduce exactly. The crate consumes the fixtures from
 * `tests/conformance/ai/php-parity/`.
 *
 * - Costs: CostCalculator over every catalog provider and alias, every listed
 *   model plus unknown IDs, against usage vectors that include cache reads, cache
 *   writes and rounding ties.
 * - Cache policy: what PromptCachePolicy injects for every registration name and
 *   what CachingTextGateway hands the inner gateway for a set of turns, plus the
 *   exact Messages body Laravel AI sends for Anthropic.
 *
 * The same tests verify the recorded bytes by default. Record mode is explicit so
 * running the PHP suite cannot bless changes to the ledger contract.
 */
final class AiParityConformanceTest extends TestCase
{
    private const COST_FORMAT = 'opencompany.ai-costs/v1';

    private const CACHE_FORMAT = 'opencompany.ai-cache-policy/v1';

    private const FIXTURE = 'tests/conformance/ai/php-parity';

    /**
     * Usage vectors: prompt, completion, cache write, cache read, reasoning tokens.
     * The tie vectors hit three-decimal catalog prices where the USD value lands
     * exactly between two eight-decimal amounts.
     */
    private const USAGES = [
        'plain' => [1_000, 500, 0, 0, 0],
        'zero' => [0, 0, 0, 0, 0],
        'cache_read_and_write' => [10_000, 2_000, 6_000, 3_000, 0],
        'reasoning' => [250, 900, 0, 0, 700],
        'cache_exceeds_input' => [100, 10, 80, 80, 0],
        'large' => [1_234_567, 89_012, 45_678, 234_567, 12_345],
        'one_token_each' => [1, 1, 1, 1, 0],
        'tie_input' => [3, 0, 0, 0, 0],
        'tie_output' => [0, 3, 0, 0, 0],
        'tie_cache_read' => [0, 0, 0, 3, 0],
    ];

    /** Every registration name (canonical IDs and aliases) over every model. */
    public function test_cost_estimates(): void
    {
        $catalog = new AiCatalog;
        $costs = new CostCalculator($catalog);
        $models = [];
        foreach ($catalog->registrationNames() as $name) {
            $provider = $catalog->provider($name);
            // Unknown and empty IDs are valid runtime inputs and take provider fallbacks.
            foreach ([...array_keys($provider->models), 'future-model', 'Custom/Model-X', ''] as $model) {
                $info = $catalog->model($name, $model);
                $estimates = [];
                foreach (self::USAGES as $label => [$prompt, $completion, $write, $read, $reasoning]) {
                    $estimates[$label] = $costs->estimate($name, $model, new Usage($prompt, $completion, $write, $read, $reasoning));
                }
                $models[] = [
                    'provider' => $name,
                    'canonical' => $provider->id,
                    'model' => $model,
                    'status' => $info->status,
                    'pricing' => $info->pricing?->toArray(),
                    'estimates' => $estimates,
                ];
            }
        }

        $this->snapshot('costs', [
            'format' => self::COST_FORMAT,
            'usages' => self::USAGES,
            'models' => $models,
        ]);
    }

    /** Cache options per registration name and the gateway's rewrite per turn. */
    public function test_prompt_cache_policy(): void
    {
        $catalog = new AiCatalog;
        $policy = new PromptCachePolicy($catalog);

        $providers = [];
        foreach ($catalog->registrationNames() as $name) {
            $providers[] = [
                'name' => $name,
                'canonical' => $catalog->canonicalProvider($name),
                'options' => $policy->providerOptions($name),
                'wrapped' => $policy->shouldWrap($name),
            ];
        }

        $inner = new AiParityRecordingGateway;
        $gateway = new CachingTextGateway($inner, $policy);
        $events = app(Dispatcher::class);
        $turns = [];
        try {
            foreach (self::turns() as $name => $turn) {
                $calls = [];
                foreach ($catalog->providers() as $info) {
                    $provider = new AiParityFixtureProvider($info->id, $info->driver);
                    $calls[$info->id] = $this->throughGateway($gateway, $inner, $provider, $turn);
                }

                // The real Anthropic gateway turns the rewritten input into a wire body.
                $messages = self::conversation($turn['messages'] ?? 1);
                $tools = ($turn['tools'] ?? false) ? [new AiParityFixtureWeatherTool] : [];
                Http::fake(fn () => Http::response(self::anthropicReply()));
                app()->forgetInstance(SystemPromptBag::class);
                if (array_key_exists('bag', $turn)) {
                    app()->instance(SystemPromptBag::class, new SystemPromptBag($turn['bag']));
                }
                $wire = new CachingTextGateway(new AnthropicGateway($events), $policy);
                $wire->generateText(
                    new AiParityFixtureProvider('anthropic', 'anthropic'),
                    'claude-sonnet-4-5-20250929',
                    $turn['instructions'] ?? null,
                    $messages,
                    $tools,
                    null,
                    self::callOptions($turn['options'] ?? null),
                );
                $recorded = Http::recorded();
                $body = $recorded->last()[0]->data();

                $turns[] = $turn + [
                    'name' => $name,
                    'messages' => count($messages),
                    'gateway' => $calls,
                    'anthropic_wire' => $body,
                    // PHP's cache_control is an ineffective top-level field. Pin the
                    // effective Anthropic breakpoints in Rust and require unsupported
                    // providers that share the driver (MiniMax) to omit the field.
                    'expected_fix' => self::cacheBreakpoints($turn, $body),
                ];
            }
        } finally {
            app()->forgetInstance(SystemPromptBag::class);
        }

        $this->snapshot('cache-policy', [
            'format' => self::CACHE_FORMAT,
            'providers' => $providers,
            'turns' => $turns,
        ]);
    }

    /** Run one turn through CachingTextGateway and capture what the inner gateway receives. */
    private function throughGateway(CachingTextGateway $gateway, AiParityRecordingGateway $inner, TextProvider $provider, array $turn): array
    {
        app()->forgetInstance(SystemPromptBag::class);
        if (array_key_exists('bag', $turn)) {
            app()->instance(SystemPromptBag::class, new SystemPromptBag($turn['bag']));
        }
        $options = self::callOptions($turn['options'] ?? null);
        $gateway->generateText(
            $provider,
            'fixture-model',
            $turn['instructions'] ?? null,
            self::conversation($turn['messages'] ?? 1),
            ($turn['tools'] ?? false) ? [new AiParityFixtureWeatherTool] : [],
            null,
            $options,
        );

        $options = $inner->options;

        return [
            'instructions' => $inner->instructions,
            'driver' => $provider->driver(),
            'max_tokens' => $options?->maxTokens,
            'temperature' => $options?->temperature,
            'top_p' => $options?->topP,
            // The Laravel AI driver value is the provider-option key.
            'provider_options' => $options?->providerOptions($provider->driver()) ?? [],
        ];
    }

    /** Call-level options, optionally merged with provider options as the runtime does. */
    private static function callOptions(?array $spec): ?TextGenerationOptions
    {
        if ($spec === null) {
            return null;
        }

        $base = new TextGenerationOptions(
            maxTokens: $spec['max_tokens'] ?? null,
            temperature: $spec['temperature'] ?? null,
            topP: $spec['top_p'] ?? null,
        );

        return isset($spec['provider_options'])
            ? new MergedTextGenerationOptions($base, $spec['provider_options'])
            : $base;
    }

    /**
     * Turn inputs. `instructions` is the caller's system prompt, `bag` binds a
     * SystemPromptBag when present, `options` are call-level generation options.
     */
    private static function turns(): array
    {
        return [
            'plain' => ['instructions' => null],
            'fallback_instructions' => ['instructions' => 'Fallback instructions'],
            'empty_bag_keeps_fallback' => ['instructions' => '  Fallback stays as written  ', 'bag' => ['  ', '']],
            'bag_replaces_fallback' => ['instructions' => 'Fallback', 'bag' => ['  Stable identity  ', "\n Volatile context \n"]],
            'bag_joins_prompts' => ['bag' => ['First', 'Second', 'Third']],
            'bag_skips_blank_prompts' => ['bag' => ['First', ' ', '', 'Second']],
            'sampling_options' => ['instructions' => 'Fallback', 'options' => ['max_tokens' => 120, 'temperature' => 0.2, 'top_p' => 0.9]],
            'tools_and_long_conversation' => ['instructions' => 'Fallback', 'messages' => 12, 'tools' => true, 'options' => ['max_tokens' => 4096]],
            'call_level_cache_control' => ['instructions' => 'Stable instructions', 'options' => ['provider_options' => ['anthropic' => ['cache_control' => ['type' => 'ephemeral', 'ttl' => '1h']]]]],
            'call_level_thinking' => ['options' => ['max_tokens' => 4096, 'provider_options' => ['anthropic' => ['thinking' => ['type' => 'enabled', 'budget_tokens' => 2048]]]]],
        ];
    }

    /** Fixed Anthropic marker locations. The long-history case opts into a stable prefix. */
    private static function cacheBreakpoints(array $turn, array $phpBody): array
    {
        $breakpoints = [];
        if (isset($phpBody['system'])) {
            $breakpoints[] = '/system/0/cache_control';
        }
        if ($turn['tools'] ?? false) {
            $breakpoints[] = '/tools/0/cache_control';
        }
        $stablePrefix = count($phpBody['messages']) > 10 ? 10 : 0;
        if ($stablePrefix > 0) {
            $breakpoints[] = '/messages/9/content/0/cache_control';
        }

        return ['conversation_prefix' => $stablePrefix, 'anthropic_breakpoints' => $breakpoints];
    }

    /** An alternating history of the requested length, starting with the user. */
    private static function conversation(int $count): array
    {
        $messages = [];
        for ($index = 1; $index <= $count; $index++) {
            $messages[] = $index % 2 === 1
                ? new UserMessage("Turn {$index}")
                : new AssistantMessage("Reply {$index}", new Collection);
        }

        return $messages;
    }

    private static function anthropicReply(): array
    {
        return [
            'id' => 'msg_fixture',
            'type' => 'message',
            'role' => 'assistant',
            'model' => 'claude-sonnet-4-5-20250929',
            'content' => [['type' => 'text', 'text' => 'ok']],
            'stop_reason' => 'end_turn',
            'usage' => ['input_tokens' => 1, 'output_tokens' => 1],
        ];
    }

    /** Verify exact generated bytes; RECORD_AI_PARITY=1 rewrites the fixtures. */
    private function snapshot(string $name, array $document): void
    {
        $file = base_path(self::FIXTURE."/{$name}.json");
        $body = json_encode($document, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n";
        if (getenv('RECORD_AI_PARITY') === '1') {
            $this->assertSame(strlen($body), file_put_contents($file, $body), $name);

            return;
        }

        $this->assertFileExists($file);
        $this->assertSame(file_get_contents($file), $body, $name);
    }
}

/** Captures the arguments CachingTextGateway passes through, without any provider I/O. */
final class AiParityRecordingGateway implements TextGateway
{
    public ?string $instructions = null;

    public ?TextGenerationOptions $options = null;

    public function generateText(
        TextProvider $provider,
        string $model,
        ?string $instructions,
        array $messages = [],
        array $tools = [],
        ?array $schema = null,
        ?TextGenerationOptions $options = null,
        ?int $timeout = null,
    ): TextResponse {
        $this->instructions = $instructions;
        $this->options = $options;

        return new TextResponse('ok', new Usage, new Meta($provider->name(), $model));
    }

    public function streamText(
        string $invocationId,
        TextProvider $provider,
        string $model,
        ?string $instructions,
        array $messages = [],
        array $tools = [],
        ?array $schema = null,
        ?TextGenerationOptions $options = null,
        ?int $timeout = null,
    ): Generator {
        $this->instructions = $instructions;
        $this->options = $options;

        yield from [];
    }

    public function onToolInvocation(Closure $invoking, Closure $invoked): self
    {
        return $this;
    }
}

/** A text provider whose name and driver come from the catalog; no request is ever sent. */
final class AiParityFixtureProvider extends OpenAiProvider
{
    public function __construct(string $name, string $driver)
    {
        $events = app(Dispatcher::class);

        parent::__construct(
            new OpenAiGateway($events),
            ['name' => $name, 'driver' => $driver, 'key' => 'fixture'],
            $events,
        );
    }
}

/** A one-parameter client tool, so the recorded wire bodies include tool definitions. */
final class AiParityFixtureWeatherTool implements Tool
{
    public function description(): string
    {
        return 'Current weather for a city';
    }

    public function handle(Request $request): string
    {
        return 'ok';
    }

    public function schema(JsonSchema $schema): array
    {
        return ['city' => $schema->string()];
    }
}
