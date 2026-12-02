<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Web\Safety\WebRequestGuard;
use App\Models\AgentPermission;
use App\Models\McpServer;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Client\Request;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Str;
use Tests\TestCase;

/** MCP registration, discovery and grant cleanup use the scoped v1 routes. */
class McpServersContractTest extends TestCase
{
    use RefreshDatabase;

    private string $base;

    protected function setUp(): void
    {
        parent::setUp();
        $this->actingAs(User::factory()->create());
        $this->base = "/api/v1/workspaces/{$this->workspace->id}/mcp-servers";
        Http::preventStrayRequests();
        // Exercise the guard and MCP client with deterministic DNS and no network.
        $this->app->instance(WebRequestGuard::class, new class extends WebRequestGuard
        {
            protected function resolveIpAddresses(string $host): array
            {
                return ['93.184.216.34'];
            }
        });
    }

    public function test_list_is_empty_until_registration_and_orders_servers_by_name(): void
    {
        $this->getJson($this->base)->assertOk()->assertJsonCount(0, 'data');
        $this->server('Zebra');
        $this->server('Alpha');
        $this->getJson($this->base)->assertOk()->assertJsonCount(2, 'data')
            ->assertJsonPath('data.0.name', 'Alpha')->assertJsonPath('data.1.name', 'Zebra');
    }

    public function test_registration_validates_the_definition_before_writing(): void
    {
        $headers = ['Idempotency-Key' => 'invalid-definition'];
        $this->postJson($this->base, [], $headers)->assertUnprocessable()
            ->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors(['name', 'url']);
        $this->postJson($this->base, ['name' => 'Invalid', 'url' => 'not-a-url'], $headers)
            ->assertUnprocessable()->assertJsonValidationErrors(['url']);
        $this->assertSame(0, McpServer::count());
        Http::assertNothingSent();
    }

    public function test_registration_discovers_tools_and_failed_discovery_preserves_a_disabled_definition(): void
    {
        $this->fakeMcpServer();
        $body = [
            'name' => 'Research server', 'url' => 'https://mcp.example.test/api',
            'auth_type' => 'bearer', 'auth_config' => ['token' => 'fixture-token-1234'],
        ];
        $id = $this->postJson($this->base, $body, ['Idempotency-Key' => 'discover-at-create'])->assertCreated()
            ->assertJsonPath('slug', 'research_server')->assertJsonPath('enabled', true)
            ->assertJsonPath('tools.0.name', 'lookup')->assertJsonMissingPath('auth_config')->json('id');
        $this->assertSame('lookup', McpServer::findOrFail($id)->discovered_tools[0]['name']);

        $failed = $this->postJson($this->base, [...$body, 'url' => 'https://failure.example.test/api'], ['Idempotency-Key' => 'create-with-failure'])
            ->assertCreated()->assertJsonPath('slug', 'research_server_1')->assertJsonPath('enabled', false)
            ->assertJsonPath('tools_stale', true)->assertJsonMissingPath('warning')->json('id');
        $this->assertDatabaseHas('mcp_servers', ['id' => $failed, 'name' => 'Research server']);
    }

    public function test_show_and_update_keep_credentials_private_and_persist_the_definition(): void
    {
        $server = $this->server('Show Test', ['auth_type' => 'bearer', 'auth_config' => ['token' => 'fixture-token-5678'], 'icon' => 'ph:globe']);
        $url = "$this->base/{$server->id}";
        $this->getJson($url)->assertOk()->assertJsonPath('slug', 'show_test')->assertJsonPath('icon', 'ph:globe')
            ->assertJsonPath('auth_configured', true)->assertJsonPath('auth_last_four', '5678')
            ->assertJsonMissingPath('auth_config')->assertDontSee('fixture-token-5678');
        $this->getJson($this->base.'/'.Str::uuid())->assertNotFound()->assertJsonPath('code', 'not_found');

        $this->patchJson($url, ['name' => 'Renamed', 'timeout' => 60, 'description' => 'Updated', 'enabled' => false])
            ->assertOk()->assertJsonPath('enabled', false);
        $this->assertDatabaseHas('mcp_servers', ['id' => $server->id, 'name' => 'Renamed', 'timeout' => 60, 'description' => 'Updated', 'enabled' => false]);
    }

    public function test_deletion_only_cleans_generated_grants_in_the_servers_workspace(): void
    {
        $server = $this->server('Grant Server', ['discovered_tools' => [['name' => 'lookup', 'description' => 'Find matches']]]);
        $other = Workspace::create(['name' => 'Other', 'slug' => 'other-mcp-grants']);
        $local = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $foreign = User::factory()->agent()->create(['workspace_id' => $other->id]);
        $appKey = 'mcp_'.$server->slug;
        $toolKey = $server->getToolSlugs()[0];
        foreach ([$local, $foreign] as $agent) {
            foreach (['integration' => $appKey, 'tool' => $toolKey] as $scope => $key) {
                AgentPermission::create([
                    'id' => (string) Str::uuid(), 'agent_id' => $agent->id,
                    'scope_type' => $scope, 'scope_key' => $key, 'permission' => 'allow',
                ]);
            }
        }

        $this->deleteJson("$this->base/{$server->id}")->assertNoContent();
        $this->assertDatabaseMissing('mcp_servers', ['id' => $server->id]);
        foreach ([$appKey, $toolKey] as $key) {
            $this->assertDatabaseMissing('agent_permissions', ['agent_id' => $local->id, 'scope_key' => $key]);
            $this->assertDatabaseHas('agent_permissions', ['agent_id' => $foreign->id, 'scope_key' => $key]);
        }
    }

    public function test_connection_check_reports_failure_and_discovery_updates_the_cache(): void
    {
        $this->fakeMcpServer();
        $ok = $this->server('Working', ['discovered_tools' => [['name' => 'old', 'description' => 'Old tool']]]);
        $failure = $this->server('Failing', ['url' => 'https://failure.example.test/api']);
        $this->postJson("$this->base/{$ok->id}/check-connection")->assertNoContent();
        $this->postJson("$this->base/{$failure->id}/check-connection")->assertUnprocessable()
            ->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors(['url'])->assertDontSee('Fixture provider error');
        $this->postJson("$this->base/{$ok->id}/discover-tools", [], ['Idempotency-Key' => 'refresh-tools'])
            ->assertOk()->assertJsonCount(1, 'tools')->assertJsonPath('tools.0.name', 'lookup');
        $this->assertNotNull($ok->fresh()->tools_discovered_at);
        $this->assertSame(['lookup'], array_column($ok->fresh()->discovered_tools, 'name'));
    }

    /** @param array<string, mixed> $overrides */
    private function server(string $name, array $overrides = []): McpServer
    {
        return McpServer::create($overrides + [
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'name' => $name, 'slug' => Str::slug($name, '_'), 'url' => 'https://mcp.example.test/api',
            'auth_type' => 'none', 'enabled' => true, 'timeout' => 30,
        ]);
    }

    private function fakeMcpServer(): void
    {
        Http::fake([
            'https://failure.example.test/*' => Http::response('Fixture provider error', 500),
            'https://mcp.example.test/*' => function (Request $request) {
                $data = $request->data();
                $result = match ($data['method']) {
                    'initialize' => [
                        'protocolVersion' => '2025-03-26',
                        'serverInfo' => ['name' => 'fixture', 'version' => '1.0'],
                        'capabilities' => ['tools' => []],
                    ],
                    'tools/list' => ['tools' => [['name' => 'lookup', 'description' => 'Find matches', 'inputSchema' => ['type' => 'object']]]],
                };

                return Http::response(['jsonrpc' => '2.0', 'id' => $data['id'], 'result' => $result]);
            },
        ]);
    }
}
