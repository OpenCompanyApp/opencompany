<?php

namespace Tests\Feature\Api\V1;

use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Signs subscriptions locally with Reverb's real authorizer, without a WebSocket server. */
class RealtimeContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PATH = '/realtime/auth';

    protected function setUp(): void
    {
        parent::setUp();
        config([
            'broadcasting.default' => 'reverb',
            'broadcasting.connections.reverb.key' => 'test-key',
            'broadcasting.connections.reverb.secret' => 'test-secret',
            'broadcasting.connections.reverb.app_id' => 'test-app',
            'sanctum.stateful' => ['localhost'],
        ]);
        require base_path('routes/channels.php');
        $this->withHeader('Origin', 'http://localhost');
    }

    public function test_client_config_uses_the_published_reverb_endpoint(): void
    {
        config(['reverb.apps.apps.0.options.host' => null]);
        $this->assertOpenApi($this->get('http://localhost:8000/api/v1/client-config'), 'GET', '/client-config', 200)
            ->assertJsonPath('realtime.host', 'localhost')
            ->assertJsonPath('realtime.port', 8000)
            ->assertJsonPath('realtime.scheme', 'http');

        config([
            'reverb.apps.apps.0.options.host' => 'socket.example.test',
            'reverb.apps.apps.0.options.port' => 8443,
            'reverb.apps.apps.0.options.scheme' => 'https',
        ]);
        $this->assertOpenApi($this->get('http://localhost:8000/api/v1/client-config'), 'GET', '/client-config', 200)
            ->assertJsonPath('realtime.host', 'socket.example.test')
            ->assertJsonPath('realtime.port', 8443)
            ->assertJsonPath('realtime.scheme', 'https');
    }

    public function test_only_task_workspace_members_can_subscribe(): void
    {
        $user = User::factory()->create();
        $outside = Workspace::create(['name' => 'Outside', 'slug' => 'outside']);
        $foreignTask = $this->task($user, $outside);
        $memberTask = $this->task($user, $this->workspace);

        $this->authorizeChannel('private-task.'.$memberTask->id, 401);
        $this->actingAs($user);
        $this->authorizeChannel('private-task.'.$memberTask->id, 200)->assertJsonStructure(['auth']);
        $this->authorizeChannel('private-task.'.$foreignTask->id, 403)->assertJsonPath('code', 'forbidden');
        $this->authorizeChannel('private-task.'.Str::uuid(), 403);
        $this->authorizeChannel('private-task.invalid', 403);
    }

    public function test_user_channels_compare_the_complete_string_id_and_presence_is_signed(): void
    {
        $user = User::factory()->create(['id' => 'h-own']);
        $other = User::factory()->create(['id' => 'h-other']);
        $this->actingAs($user);

        $this->authorizeChannel('private-App.Models.User.'.$user->id, 200);
        $this->authorizeChannel('private-App.Models.User.'.$other->id, 403);
        $this->authorizeChannel('private-notifications.'.$other->id, 403);
        $this->authorizeChannel('presence-workspace.'.$this->workspace->id.'.online', 200)->assertJsonStructure(['auth', 'channel_data']);

        $this->assertOpenApi($this->postJson('/api/v1'.self::PATH, ['socket_id' => 'bad']), 'POST', self::PATH, 422)
            ->assertJsonValidationErrors(['socket_id', 'channel_name']);
    }

    private function authorizeChannel(string $name, int $status): TestResponse
    {
        return $this->assertOpenApi($this->post('/api/v1'.self::PATH, [
            'channel_name' => $name, 'socket_id' => '123.456',
        ]), 'POST', self::PATH, $status);
    }

    private function task(User $requester, Workspace $workspace): Task
    {
        return Task::create([
            'id' => Str::uuid()->toString(), 'title' => 'Task',
            'requester_id' => $requester->id, 'workspace_id' => $workspace->id,
        ]);
    }
}
