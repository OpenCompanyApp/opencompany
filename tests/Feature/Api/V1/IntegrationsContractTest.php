<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Web\Safety\WebRequestGuard;
use App\Models\IntegrationSetting;
use App\Models\McpServer;
use App\Models\User;
use App\Models\UserExternalIdentity;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the integrations contract without live provider accounts or traffic. */
class IntegrationsContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    protected function setUp(): void
    {
        parent::setUp();
        $this->withHeader('Origin', 'http://localhost');
        $this->app->instance(WebRequestGuard::class, new class extends WebRequestGuard
        {
            protected function resolveIpAddresses(string $host): array
            {
                return ['93.184.216.34'];
            }
        });
        Http::preventStrayRequests();
        Http::fake([
            '*/api/tags' => Http::response(['models' => [['name' => 'example:latest']]]),
            'mcp.example.test/*' => Http::response(['error' => 'Offline fixture'], 503),
        ]);
    }

    /** @return iterable<string, array{string, string, string}> */
    public static function boundaryRoutes(): iterable
    {
        $id = '11111111-1111-4111-8111-111111111111';
        $routes = [
            ['GET', '/ai-gateway/settings'], ['PUT', '/ai-gateway/settings'],
            ['GET', '/ai-gateway/keys'], ['POST', '/ai-gateway/keys'], ['DELETE', '/ai-gateway/keys/{key}'],
            ['GET', '/mcp-servers'], ['POST', '/mcp-servers'], ['POST', '/mcp-servers/check-connection'],
            ['GET', '/mcp-servers/{server}'], ['PATCH', '/mcp-servers/{server}'], ['DELETE', '/mcp-servers/{server}'],
            ['POST', '/mcp-servers/{server}/check-connection'], ['POST', '/mcp-servers/{server}/discover-tools'],
            ['GET', '/memory/settings'], ['PATCH', '/memory/settings'],
            ['GET', '/memory/summary-model-providers'],
            ['GET', '/embedding-models'], ['GET', '/reranking-models'],
            ['GET', '/ollama/status'], ['POST', '/ollama/pull-model'],
            ['GET', '/installation/codex/connection'], ['DELETE', '/installation/codex/connection'],
            ['POST', '/installation/codex/check-connection'], ['POST', '/installation/codex/device-attempts'],
            ['POST', '/installation/codex/device-attempts/{attempt}/poll'],
            ['GET', '/telegram/diagnostics'], ['POST', '/telegram/check-health'], ['POST', '/telegram/sync-profile'],
            ['PUT', '/telegram/webhook'], ['POST', '/telegram/webhook/rotate-secret'], ['POST', '/telegram/test-deliveries'],
            ['POST', '/telegram/repair'], ['GET', '/telegram/receipts'], ['POST', '/telegram/receipts/{receipt}/replay'],
            ['GET', '/telegram/deliveries'], ['POST', '/telegram/deliveries/{delivery}/retry'],
            ['POST', '/ai-providers/{provider}/refresh-models'],
        ];
        foreach (['ai-providers', 'web-providers', 'chat-providers'] as $name) {
            $routes = array_merge($routes, [
                ['GET', "/{$name}"], ['GET', "/{$name}/{provider}"], ['PATCH', "/{$name}/{provider}"],
                ['POST', "/{$name}/{provider}/check-connection"], ['GET', "/{$name}/{provider}/accounts"],
                ['POST', "/{$name}/{provider}/accounts"], ['DELETE', "/{$name}/{provider}/accounts/{alias}"],
                ['PUT', "/{$name}/{provider}/accounts/{alias}/default"],
            ]);
        }
        foreach ($routes as [$method, $path]) {
            $route = strtr($path, [
                '{provider}' => 'test-provider', '{alias}' => 'example',
                '{key}' => $id, '{server}' => $id, '{attempt}' => $id, '{receipt}' => $id, '{delivery}' => $id,
            ]);
            yield "{$method} {$path}" => [$method, $path, $route];
        }
    }

    #[DataProvider('boundaryRoutes')]
    public function test_workspace_boundary_is_checked_before_the_resource(string $method, string $template, string $route): void
    {
        $routePrefix = '/api/v1/workspaces/';
        $this->assertOpenApi($this->json($method, $routePrefix.$this->workspace->id.$route), $method, self::PREFIX.$template, 401);

        $viewer = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $viewer->id, 'role' => 'viewer']);
        $this->actingAs($viewer);
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $this->assertOpenApi($this->json($method, $routePrefix.$foreign->id.$route), $method, self::PREFIX.$template, 404)
            ->assertJsonPath('code', 'not_found');

        if ($method !== 'GET') {
            $this->assertOpenApi($this->json($method, $routePrefix.$this->workspace->id.$route), $method, self::PREFIX.$template, 403)
                ->assertJsonPath('code', 'role_read_only');
        }
    }

    public function test_gateway_settings_and_key_lifecycle_keep_issued_credentials_out_of_lists_and_plaintext_replay_storage(): void
    {
        $this->actingAs(User::factory()->create());
        $this->requestContract('GET', '/ai-gateway/settings', 200)->assertJsonPath('enabled', false);
        $this->requestContract('PUT', '/ai-gateway/settings', 200, ['enabled' => true, 'enabled_models' => []])
            ->assertJsonPath('enabled', true);

        $path = '/ai-gateway/keys';
        $this->requestContract('POST', $path, 422, ['name' => 'Dev'])
            ->assertJsonValidationErrors(['idempotency_key']);
        $this->withHeader('Idempotency-Key', 'gateway-key-create');
        $created = $this->requestContract('POST', $path, 201, ['name' => 'Dev', 'expires_in_days' => 3]);
        $this->requestContract('POST', $path, 201, ['name' => 'Dev', 'expires_in_days' => 3])
            ->assertExactJson($created->json());
        $this->requestContract('POST', $path, 409, ['name' => 'Different']);
        self::assertStringNotContainsString($created->json('key'), DB::table('work_request_replays')->value('body'));

        $this->withHeader('Idempotency-Key', 'gateway-another-key');
        $second = $this->requestContract('POST', $path, 201, ['name' => 'Second']);
        $page = $this->requestContract('GET', $path.'?limit=1', 200, template: $path)
            ->assertJsonMissingPath('data.0.key')->assertJsonPath('meta.has_more', true);
        $this->requestContract('GET', $path.'?limit=1&cursor='.$page->json('meta.next_cursor'), 200, template: $path)
            ->assertJsonPath('meta.has_more', false);
        $this->requestContract('DELETE', $path.'/'.$second->json('id'), 204, template: $path.'/{key}');
        $this->requestContract('GET', $path, 200)->assertJsonCount(1, 'data');
        $this->requestContract('GET', $path.'?include_revoked=true', 200, template: $path)->assertJsonCount(2, 'data');
    }

    public function test_mcp_server_creation_replays_and_private_urls_and_tokens_stay_write_only(): void
    {
        $this->actingAs(User::factory()->create())->withHeader('Idempotency-Key', 'mcp-create');
        $body = [
            'name' => 'Fixture server', 'url' => 'https://mcp.example.test/mcp?token=private-url-proof',
            'auth_type' => 'bearer', 'auth_config' => ['token' => 'example-secret-1234'],
        ];
        $created = $this->requestContract('POST', '/mcp-servers', 201, $body)
            ->assertJsonPath('url', null)
            ->assertJsonPath('auth_configured', true)
            ->assertJsonPath('auth_last_four', '1234')
            ->assertJsonPath('tools_stale', true)
            ->assertJsonMissingPath('auth_config');
        $this->requestContract('POST', '/mcp-servers', 201, $body)->assertExactJson($created->json());
        $path = '/mcp-servers/'.$created->json('id');
        $this->requestContract('GET', $path, 200, template: '/mcp-servers/{server}');
        $this->requestContract('PATCH', $path, 200, ['name' => 'Renamed', 'description' => 'Updated'], '/mcp-servers/{server}')
            ->assertJsonPath('auth_last_four', '1234');
        $this->requestContract('POST', $path.'/check-connection', 422, template: '/mcp-servers/{server}/check-connection')
            ->assertDontSee('private-url-proof');
        $this->requestContract('POST', $path.'/discover-tools', 422, template: '/mcp-servers/{server}/discover-tools');
        $this->requestContract('GET', '/mcp-servers', 200)->assertJsonCount(1, 'data');

        $foreign = Workspace::create(['name' => 'Another workspace', 'slug' => 'another']);
        McpServer::query()->whereKey($created->json('id'))->update(['workspace_id' => $foreign->id]);
        $this->requestContract('DELETE', $path, 404, template: '/mcp-servers/{server}');
        McpServer::query()->whereKey($created->json('id'))->update(['workspace_id' => $this->workspace->id]);
        $this->requestContract('DELETE', $path, 204, template: '/mcp-servers/{server}');
    }

    public function test_provider_catalog_and_named_account_use_validated_workspace_configuration(): void
    {
        $this->actingAs(User::factory()->create());
        $path = '/web-providers';
        $page = $this->requestContract('GET', $path.'?limit=1', 200, template: $path)
            ->assertJsonPath('meta.has_more', true);
        $this->requestContract('GET', $path.'?limit=1&cursor='.$page->json('meta.next_cursor'), 200, template: $path)
            ->assertJsonCount(1, 'data');
        $provider = "$path/web.tavily";
        $template = $path.'/{provider}';
        $this->withHeader('Idempotency-Key', 'provider-account-create');
        $this->requestContract('POST', "$provider/accounts", 201, ['alias' => 'example'], "$template/accounts")
            ->assertJsonPath('alias', 'example');
        $this->requestContract('GET', "$provider/accounts", 200, template: "$template/accounts")->assertJsonCount(1, 'data');
        $this->requestContract('PATCH', "$provider?account=example", 200, ['enabled' => true, 'config' => ['api_key' => 'provider-test-secret']], $template)
            ->assertJsonPath('credentials.api_key', true)->assertJsonMissingPath('config.api_key');
        $this->requestContract('GET', "$provider?account=example", 200, template: $template)->assertDontSee('provider-test-secret');
        $this->requestContract('POST', "$provider/check-connection?account=example", 204, template: "$template/check-connection");
        $this->requestContract('PATCH', $provider, 422, ['config' => ['unexpected_key' => 'bogus']], $template)
            ->assertJsonValidationErrors(['config']);
        $this->requestContract('PUT', "$provider/accounts/example/default", 204, template: "$template/accounts/{alias}/default");
        $this->requestContract('DELETE', "$provider/accounts/example", 204, template: "$template/accounts/{alias}");
    }

    public function test_static_chat_provider_accounts_store_distinct_credentials_and_use_aliases(): void
    {
        $this->actingAs(User::factory()->create());
        $path = '/chat-providers/slack';
        $template = '/chat-providers/{provider}';
        $this->requestContract('PATCH', $path, 200, [
            'enabled' => true, 'config' => ['api_key' => 'fixture-slack-main', 'signing_secret' => 'fixture-main-signature'],
        ], $template)->assertJsonMissingPath('config.api_key')->assertJsonMissingPath('config.signing_secret');

        $this->withHeader('Idempotency-Key', 'create-slack-ops');
        $this->requestContract('POST', "$path/accounts", 201, ['alias' => 'ops'], "$template/accounts");
        $this->requestContract('PATCH', "$path?account=ops", 200, [
            'enabled' => true, 'config' => ['api_key' => 'fixture-slack-ops', 'signing_secret' => 'fixture-ops-signature'],
        ], $template)->assertDontSee('fixture-slack-ops')->assertDontSee('fixture-ops-signature');

        $accounts = IntegrationSetting::query()->where('workspace_id', $this->workspace->id)
            ->where('integration_id', 'slack')->get()->keyBy('account_alias');
        $this->assertSame('fixture-slack-main', $accounts['']->getConfigValue('api_key'));
        $this->assertSame('fixture-slack-ops', $accounts['ops']->getConfigValue('api_key'));
        $this->assertTrue($accounts['']->is_default);
        $this->assertFalse($accounts['ops']->is_default);

        $this->requestContract('PUT', "$path/accounts/ops/default", 204, template: "$template/accounts/{alias}/default");
        $listed = $this->requestContract('GET', "$path/accounts", 200, template: "$template/accounts")
            ->assertJsonCount(2, 'data')->assertDontSee('fixture-slack-main')->assertDontSee('fixture-slack-ops')->json('data');
        $this->assertTrue(collect($listed)->firstWhere('alias', 'ops')['is_default']);
        $this->assertFalse(collect($listed)->firstWhere('alias', '')['is_default']);
    }

    public function test_provider_configuration_rejects_invalid_account_aliases_before_storage(): void
    {
        $this->actingAs(User::factory()->create());

        foreach (['Ops-Team', str_repeat('a', 33)] as $alias) {
            $this->requestContract('PATCH', '/chat-providers/slack?account='.$alias, 422, [
                'enabled' => true, 'config' => ['api_key' => 'fixture-slack-invalid'],
            ], '/chat-providers/{provider}')->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors(['account']);
        }

        $this->assertDatabaseMissing('integration_settings', ['workspace_id' => $this->workspace->id, 'integration_id' => 'slack']);
    }

    public function test_memory_catalog_settings_and_stream_validation(): void
    {
        $this->actingAs(User::factory()->create());
        $this->requestContract('GET', '/memory/settings', 200);
        $path = '/memory/summary-model-providers';
        $providers = $this->requestContract('GET', $path.'?limit=1', 200, template: $path)
            ->assertJsonStructure(['data' => [['id', 'configured', 'models']]])
            ->assertJsonPath('meta.has_more', true);
        $this->requestContract('GET', $path.'?limit=1&cursor='.$providers->json('meta.next_cursor'), 200, template: $path);
        $this->requestContract('PATCH', '/memory/settings', 200, ['memory_reranking_enabled' => false])
            ->assertJsonPath('memory_reranking_enabled', false);
        $this->requestContract('GET', '/embedding-models', 200)->assertJsonStructure(['data', 'meta']);
        $this->requestContract('GET', '/reranking-models', 200)->assertJsonStructure(['data', 'meta']);
        $this->requestContract('GET', '/ollama/status', 200)->assertJsonPath('online', true);
        $this->requestContract('POST', '/ollama/pull-model', 422)->assertJsonValidationErrors(['model']);
    }

    public function test_changing_the_default_embedding_model_resets_vectors_once(): void
    {
        $this->actingAs(User::factory()->create());
        Log::spy();
        $settings = ['memory_embedding_model' => 'ollama:fixture-embed:latest'];

        // A workspace can already have embeddings before its first override is saved.
        $this->requestContract('PATCH', '/memory/settings', 200, $settings);
        $this->requestContract('PATCH', '/memory/settings', 200, $settings);

        Log::shouldHaveReceived('info')
            ->with('Embedding model changed, embedding data reset', ['new_model' => $settings['memory_embedding_model']])
            ->once();
    }

    public function test_ollama_stream_reports_success_and_sanitizes_provider_failures(): void
    {
        $this->actingAs(User::factory()->create());
        Http::fake([
            '*/api/pull' => Http::sequence()
                ->push("{\"status\":\"pulling\",\"completed\":1,\"total\":2}\n{\"status\":\"success\"}")
                ->push('{"error":"provider returned private details"}'),
        ]);
        $path = '/ollama/pull-model';

        $success = $this->requestContract('POST', $path, 200, ['model' => 'fixture']);
        self::assertSame([
            ['status' => 'pulling', 'completed' => 1, 'total' => 2, 'percent' => 50],
            ['status' => 'success', 'done' => true, 'success' => true],
        ], $this->streamFrames($success));

        $failure = $this->requestContract('POST', $path, 200, ['model' => 'fixture']);
        self::assertSame([
            ['done' => true, 'success' => false, 'error' => 'Ollama could not complete the model pull.'],
        ], $this->streamFrames($failure));
    }

    /** Collect flushed chunks as an HTTP client would receive them. */
    private function streamFrames(TestResponse $response): array
    {
        $body = '';
        ob_start(function (string $chunk) use (&$body): string {
            $body .= $chunk;

            return '';
        });
        try {
            $response->baseResponse->sendContent();
        } finally {
            ob_end_flush();
        }

        return array_map(
            static fn (string $frame): array => json_decode(substr($frame, 6), true, flags: JSON_THROW_ON_ERROR),
            explode("\n\n", trim($body)),
        );
    }

    public function test_codex_device_attempts_are_operator_only_and_do_not_return_provider_exchange_data(): void
    {
        $user = User::factory()->create();
        $this->actingAs($user);
        $this->requestContract('GET', '/installation/codex/connection', 403)->assertJsonPath('code', 'platform_operator_required');
        config(['authorization.platform_operator_emails' => [$user->email]]);
        Http::fake([
            '*/deviceauth/usercode' => Http::response(['user_code' => 'EXAMPLE', 'device_auth_id' => 'private-exchange-id', 'interval' => 5]),
            '*/deviceauth/token' => Http::response([], 403),
        ]);

        $this->requestContract('GET', '/installation/codex/connection', 200)->assertJsonPath('authenticated', false);
        $attempt = $this->withHeader('Idempotency-Key', 'codex-device-attempt')
            ->requestContract('POST', '/installation/codex/device-attempts', 201)
            ->assertDontSee('private-exchange-id');
        $this->requestContract('POST', '/installation/codex/device-attempts/'.$attempt->json('id').'/poll', 200,
            template: '/installation/codex/device-attempts/{attempt}/poll')->assertJsonPath('status', 'pending');
        $this->requestContract('DELETE', '/installation/codex/connection', 204);
    }

    public function test_telegram_diagnostics_and_log_queries_use_the_local_bot(): void
    {
        $this->actingAs(User::factory()->create());
        $this->requestContract('GET', '/telegram/diagnostics', 404);
        IntegrationSetting::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'integration_id' => 'telegram', 'enabled' => true, 'config' => [],
        ]);

        $this->requestContract('GET', '/telegram/diagnostics', 200)->assertJsonPath('failed_receipts_24h', 0);
        $this->requestContract('GET', '/telegram/receipts', 200)->assertJsonCount(0, 'data');
        $this->requestContract('GET', '/telegram/deliveries', 200)->assertJsonCount(0, 'data');
        $invalid = new \Illuminate\Pagination\Cursor(['received_at' => '2026-02-30 00:00:00', 'id' => (string) Str::uuid()]);
        $this->requestContract('GET', '/telegram/receipts?cursor='.$invalid->encode(), 422, template: '/telegram/receipts')
            ->assertJsonValidationErrors(['cursor']);
        $this->withHeader('Idempotency-Key', 'expire-telegram-interactions');
        $this->requestContract('POST', '/telegram/repair', 200, ['actions' => ['expire_interactions']]);
        $this->requestContract('POST', '/telegram/repair', 422, ['actions' => ['unknown']])->assertJsonValidationErrors(['actions.0']);
        $this->withHeader('Idempotency-Key', 'telegram-test-send');
        $this->requestContract('POST', '/telegram/test-deliveries', 422)->assertJsonValidationErrors(['telegram']);
    }

    public function test_telegram_profile_updates_and_test_deliveries_exclude_secrets(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        config(['telegram.bot_api_base_url' => 'https://telegram.example.test']);
        Http::fake([
            'telegram.example.test/*/getMe' => Http::response(['ok' => true, 'result' => ['id' => 42, 'username' => 'fixture_bot']]),
            'telegram.example.test/*/getWebhookInfo' => Http::response(['ok' => true, 'result' => ['pending_update_count' => 0]]),
            'telegram.example.test/*/sendMessage' => Http::response(['ok' => true, 'result' => ['message_id' => 81]]),
            'telegram.example.test/*' => Http::response(['ok' => true, 'result' => true]),
        ]);
        $setting = IntegrationSetting::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'integration_id' => 'telegram', 'enabled' => true, 'config' => ['api_key' => 'telegram-fixture-token'],
        ]);
        UserExternalIdentity::create([
            'id' => (string) Str::uuid(), 'provider' => 'telegram', 'user_id' => $actor->id,
            'external_id' => '777', 'display_name' => 'Fixture Telegram',
        ]);

        $this->withHeader('Idempotency-Key', 'telegram-setup');
        $this->requestContract('PUT', '/telegram/webhook', 200)
            ->assertJsonPath('bot_username', 'fixture_bot')->assertDontSee('telegram-fixture-token');
        $this->requestContract('POST', '/telegram/check-health', 200)->assertJsonPath('pending_update_count', 0);
        $this->requestContract('POST', '/telegram/sync-profile', 200)
            ->assertJsonPath('command_sync_status', 'synced');
        $previousSecret = $setting->refresh()->getConfigValue('webhook_secret');
        $rotated = $this->requestContract('POST', '/telegram/webhook/rotate-secret', 200)->assertJsonMissingPath('webhook_secret');
        $rotatedSecret = $setting->refresh()->getConfigValue('webhook_secret');
        $this->requestContract('POST', '/telegram/webhook/rotate-secret', 200)->assertExactJson($rotated->json());
        self::assertSame($rotatedSecret, $setting->refresh()->getConfigValue('webhook_secret'));
        self::assertNotSame($previousSecret, $setting->refresh()->getConfigValue('webhook_secret'));

        $this->withHeader('Idempotency-Key', 'telegram-diagnostic-delivery');
        $create = $this->requestContract('POST', '/telegram/test-deliveries', 201)
            ->assertJsonPath('target', 'Fixture Telegram')->assertJsonPath('delivery.status', 'pending');
        $this->requestContract('POST', '/telegram/test-deliveries', 201)->assertExactJson($create->json());
        $this->requestContract('GET', '/telegram/deliveries', 200)
            ->assertJsonCount(1, 'data')->assertJsonMissingPath('data.0.request_payload');
    }

    private function requestContract(string $method, string $path, int $status, array $body = [], ?string $template = null): TestResponse
    {
        return $this->assertOpenApi(
            $this->json($method, '/api/v1/workspaces/'.$this->workspace->id.$path, $body),
            $method,
            self::PREFIX.($template ?? $path),
            $status,
        );
    }
}
