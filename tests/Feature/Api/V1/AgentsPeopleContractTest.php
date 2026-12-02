<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Knowledge\Application\CreateAgentIdentityTree;
use App\Events\AgentStatusUpdated;
use App\Events\PersonPresenceUpdated;
use App\Events\VersionedAgentStatusUpdated;
use App\Models\AuthorizationLedgerEntry;
use App\Models\Channel;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Event;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Covers the versioned directory, lifecycle and the higher-privilege agent mutations. */
class AgentsPeopleContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    private User $admin;
    private User $member;
    private User $viewer;
    private User $agent;

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
        $this->admin = $this->human('admin', 'Ada');
        $this->member = $this->human('member', 'Bea');
        $this->viewer = $this->human('viewer', 'Cora');
        $this->agent = User::factory()->agent()->create([
            'name' => 'Agent',
            'workspace_id' => $this->workspace->id,
            'manager_id' => $this->member->id,
        ]);
    }

    public function test_agent_workflow_reads_creates_edits_and_deletes(): void
    {
        $this->actingAs($this->admin);
        $body = [
            'name' => 'New Agent', 'brain' => 'ollama:fixture', 'agent_type' => 'writer',
            'current_task' => 'Review the draft', 'identity' => ['identity' => '# Identity'],
        ];
        $this->expectApi('POST', '/agents', '/agents', 422, [...$body, 'brain' => 'malformed'])
            ->assertJsonValidationErrors(['brain']);
        $created = $this->expectApi('POST', '/agents', '/agents', 201, $body)
            ->assertJsonPath('manager_id', $this->admin->id)
            ->assertJsonPath('current_task', 'Review the draft');
        $id = $created->json('id');
        $this->expectApi('GET', '/agents/{agent}', "/agents/{$id}", 200)->assertJsonPath('name', 'New Agent');
        $this->expectApi('GET', '/agent-models', '/agent-models', 200)->assertJsonStructure(['models']);
        $this->expectApi('PATCH', '/agents/{agent}', "/agents/{$id}", 200, [
            'name' => 'Edited Agent', 'current_task' => null, 'sleeping_until' => '2027-01-02T03:04:00.000Z',
        ])->assertJsonPath('name', 'Edited Agent')->assertJsonPath('current_task', null);
        $this->expectApi('DELETE', '/agents/{agent}', "/agents/{$id}", 204);
        $this->expectApi('GET', '/agents/{agent}', "/agents/{$id}", 404)->assertJsonPath('code', 'not_found');
    }

    public function test_agent_creation_replays_the_committed_response_after_authorization(): void
    {
        $this->actingAs($this->admin);
        $url = '/api/v1/workspaces/'.$this->workspace->id.'/agents';
        $body = [
            'name' => 'Replay Agent',
            'agent_type' => 'writer',
            'brain' => 'ollama:fixture',
            'manager_id' => $this->member->id,
            'identity' => ['identity' => '# Replay', 'instructions' => 'Follow the draft'],
        ];
        $headers = ['Idempotency-Key' => 'agent-provisioning-1'];

        foreach ([[], ['Idempotency-Key' => 'invalid key']] as $invalid) {
            $this->assertOpenApi($this->postJson($url, $body, $invalid), 'POST', self::PREFIX.'/agents', 422)
                ->assertJsonValidationErrors(['idempotency_key']);
        }

        $created = $this->assertOpenApi($this->postJson($url, $body, $headers), 'POST', self::PREFIX.'/agents', 201);
        $agent = $this->workspace->agents()->findOrFail($created->json('id'));
        $agent->update(['name' => 'Renamed after provisioning']);

        $reordered = [...array_reverse($body, true), 'identity' => array_reverse($body['identity'], true)];
        $this->assertOpenApi($this->postJson($url, $reordered, $headers), 'POST', self::PREFIX.'/agents', 201)
            ->assertExactJson($created->json());
        $this->assertOpenApi($this->postJson($url, [...$body, 'name' => 'Different intent'], $headers), 'POST', self::PREFIX.'/agents', 409)
            ->assertJsonPath('code', 'conflict');
        self::assertSame(2, $this->workspace->agents()->count());

        // Membership still allows writes. The specific manager assignment now needs an admin.
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $this->admin->id)->update(['role' => 'member']);
        $this->assertOpenApi($this->postJson($url, $body, $headers), 'POST', self::PREFIX.'/agents', 403)
            ->assertJsonPath('code', 'agent_manager_assignment_requires_admin');
    }

    public function test_prompt_files_and_overview_follow_the_managed_agent(): void
    {
        $id = $this->agent->id;
        $folder = app(CreateAgentIdentityTree::class)->handle($this->agent, ['IDENTITY' => '- **Name**: Worker']);
        $this->agent->update(['docs_folder_id' => $folder->id]);

        $this->actingAs($this->member);
        $this->expectApi('GET', '/agents/{agent}/overview', "/agents/{$id}/overview", 200)
            ->assertJsonPath('manager.id', $this->member->id)
            ->assertJsonPath('identity.name', 'Worker');
        $this->expectApi('GET', '/agents/{agent}/identity-files', "/agents/{$id}/identity-files", 200)
            ->assertJsonCount(3, 'files');
        $this->expectApi('PUT', '/agents/{agent}/identity-files/{kind}', "/agents/{$id}/identity-files/memory", 422)
            ->assertJsonValidationErrors(['content']);
        $this->expectApi('PUT', '/agents/{agent}/identity-files/{kind}', "/agents/{$id}/identity-files/memory", 200, ['content' => 'Useful facts'])
            ->assertJsonPath('kind', 'memory')->assertJsonPath('content', 'Useful facts');
    }

    public function test_grant_replacement_and_manager_changes_are_admin_only_and_ledgered(): void
    {
        $id = $this->agent->id;
        $toolPath = '/agents/{agent}/grants/tools';
        $accessPath = '/agents/{agent}/grants/{scope}';
        $toolUrl = "/agents/{$id}/grants/tools";
        $accessUrl = "/agents/{$id}/grants/channels";
        $this->actingAs($this->member);
        $this->expectApi('PUT', $toolPath, $toolUrl, 403, ['grants' => []]);
        $this->expectApi('PUT', $accessPath, $accessUrl, 403, ['keys' => []]);
        $this->expectApi('PATCH', '/agents/{agent}', "/agents/{$id}", 403, ['manager_id' => $this->admin->id]);

        $this->actingAs($this->admin);
        $this->expectApi('PATCH', '/agents/{agent}', "/agents/{$id}", 200, ['manager_id' => $this->admin->id])
            ->assertJsonPath('manager_id', $this->admin->id);
        $this->expectApi('PUT', $toolPath, $toolUrl, 422, ['grants' => [['scope_key' => 'vfs_read']]]);
        $this->expectApi('PUT', $toolPath, $toolUrl, 204, ['grants' => [[
            'scope_key' => 'vfs_read', 'permission' => 'deny', 'requires_approval' => false,
        ]]]);
        $this->expectApi('PUT', $accessPath, $accessUrl, 422);
        foreach (['channels', 'document-folders', 'file-folders', 'integrations'] as $scope) {
            $this->expectApi('PUT', $accessPath, "/agents/{$id}/grants/{$scope}", 204, ['keys' => []]);
        }
        $tenant = Workspace::create(['name' => 'Elsewhere', 'slug' => 'elsewhere']);
        $channel = Channel::factory()->create(['workspace_id' => $tenant->id]);
        $this->expectApi('PUT', $accessPath, $accessUrl, 404, ['keys' => [$channel->id]]);
        self::assertSame(5, AuthorizationLedgerEntry::where('action', 'agent.grants.replace')->count());
        self::assertTrue(AuthorizationLedgerEntry::where('action', 'agent.manager.reassign')->exists());
        self::assertTrue(AuthorizationLedgerEntry::where('action', 'agent.update_grants')->where('effect', 'deny')->exists());
    }

    public function test_people_use_cursor_pagination_and_personal_presence(): void
    {
        Event::fake([PersonPresenceUpdated::class]);
        $this->actingAs($this->member);
        $page = $this->expectApi('GET', '/people', '/people?limit=1', 200)->assertJsonPath('data.0.id', $this->admin->id);
        $this->expectApi('GET', '/people', '/people?limit=1&cursor='.$page->json('meta.next_cursor'), 200)
            ->assertJsonPath('data.0.id', $this->member->id);
        $this->expectApi('GET', '/people', '/people?cursor=junk', 422)->assertJsonValidationErrors(['cursor']);
        $this->expectApi('GET', '/people/{person}', '/people/'.$this->member->id, 200)->assertJsonPath('presence', 'offline');
        $this->expectApi('PUT', '/people/me/presence', '/people/me/presence', 422, ['presence' => 'unsupported']);
        $this->expectApi('PUT', '/people/me/presence', '/people/me/presence', 204, ['presence' => 'away']);
        $this->expectApi('PUT', '/people/me/presence', '/people/me/presence', 204, ['presence' => 'away']);
        $this->expectApi('GET', '/people/{person}', '/people/'.$this->member->id, 200)->assertJsonPath('presence', 'away');
        self::assertNotNull($this->member->fresh()->last_seen_at);
        Event::assertDispatchedTimes(PersonPresenceUpdated::class, 1);
    }

    public function test_operations_enforce_authentication_tenant_and_viewer_boundaries(): void
    {
        $id = $this->agent->id;
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $foreignAgent = User::factory()->agent()->create(['workspace_id' => $foreign->id]);
        $foreignPerson = User::factory()->create();
        $requests = [
            ['POST', '/agents', '/agents', ['name' => 'X', 'agent_type' => 'general', 'brain' => 'ollama:fixture']],
            ['GET', '/agent-models', '/agent-models'],
            ['GET', '/agents/{agent}', "/agents/{$id}"],
            ['GET', '/agents/{agent}/overview', "/agents/{$id}/overview"],
            ['GET', '/agents/{agent}/identity-files', "/agents/{$id}/identity-files"],
            ['PATCH', '/agents/{agent}', "/agents/{$id}", ['name' => 'X']],
            ['DELETE', '/agents/{agent}', "/agents/{$id}"],
            ['PUT', '/agents/{agent}/identity-files/{kind}', "/agents/{$id}/identity-files/memory", ['content' => 'X']],
            ['PUT', '/agents/{agent}/grants/tools', "/agents/{$id}/grants/tools", ['grants' => []]],
            ['PUT', '/agents/{agent}/grants/{scope}', "/agents/{$id}/grants/channels", ['keys' => []]],
            ['GET', '/people', '/people'],
            ['GET', '/people/{person}', '/people/'.$this->member->id],
            ['PUT', '/people/me/presence', '/people/me/presence', ['presence' => 'online']],
        ];
        foreach ($requests as $operation) {
            [$method, $template, $path] = $operation;
            $this->expectApi($method, $template, $path, 401, $operation[3] ?? []);
        }

        $this->actingAs($this->viewer);
        foreach ($requests as $operation) {
            [$method, $template, $path] = $operation;
            $body = $operation[3] ?? [];
            $this->expectApi($method, $template, $path, 404, $body, $foreign);
            if ($method !== 'GET') {
                $this->expectApi($method, $template, $path, 403, $body);
            }
        }

        $this->actingAs($this->admin);
        foreach ($requests as $operation) {
            [$method, $template, $path] = $operation;
            if (str_contains($template, '{agent}')) {
                $this->expectApi($method, $template, str_replace($id, $foreignAgent->id, $path), 404, $operation[3] ?? []);
            }
        }
        $this->expectApi('GET', '/people/{person}', '/people/'.$foreignPerson->id, 404);
    }

    public function test_runtime_status_broadcast_has_the_versioned_workspace_shape(): void
    {
        Event::fake([VersionedAgentStatusUpdated::class]);
        $this->agent->update(['status' => 'working', 'current_task' => 'Review the draft']);
        event(new AgentStatusUpdated($this->agent));

        Event::assertDispatched(VersionedAgentStatusUpdated::class, function (VersionedAgentStatusUpdated $event): bool {
            self::assertSame('agent.status.updated', $event->broadcastAs());
            self::assertSame('private-workspace.'.$this->workspace->id.'.agents', $event->broadcastOn()->name);
            self::assertSame([
                'id' => $this->agent->id,
                'status' => 'working',
                'current_task' => 'Review the draft',
            ], $event->broadcastWith());

            return true;
        });
    }

    public function test_legacy_directory_links_keep_their_queries_at_the_configured_spa_mount(): void
    {
        $this->actingAs($this->admin);
        config(['app.spa_base_path' => '/client']);
        $slug = $this->workspace->slug;
        $query = '?source=sidebar&value=%2B';
        foreach ([
            'org' => 'org',
            'agent/'.$this->agent->id => 'agent/'.$this->agent->id,
            'profile/'.$this->agent->id => 'agent/'.$this->agent->id,
            'profile/'.$this->member->id => 'profile/'.$this->member->id,
        ] as $legacy => $destination) {
            $this->get("/w/{$slug}/{$legacy}{$query}")
                ->assertStatus(302)
                ->assertRedirect("/client/w/{$slug}/{$destination}{$query}");
        }
    }

    private function human(string $role, string $name): User
    {
        $person = User::factory()->create(['name' => $name]);
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $person->id, 'role' => $role]);

        return $person;
    }

    private function expectApi(string $method, string $template, string $path, int $status, array $body = [], ?Workspace $workspace = null): \Illuminate\Testing\TestResponse
    {
        return $this->assertOpenApi(
            $this->json($method, '/api/v1/workspaces/'.($workspace ?? $this->workspace)->id.$path, $body,
                $method === 'POST' && $template === '/agents' ? ['Idempotency-Key' => 'agent-contract-fixture'] : []),
            $method, self::PREFIX.$template, $status,
        );
    }
}
