<?php

namespace Tests\Feature\Api\V1;

use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Verifies the canonical agent roster against its schema and tenant boundary. */
class AgentContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PATH = '/workspaces/{workspace}/agents';

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
    }

    public function test_viewer_can_page_only_the_path_workspaces_agents(): void
    {
        $viewer = User::factory()->create(['id' => Str::uuid()->toString()]);
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $viewer->id)->update(['role' => 'viewer']);
        $foreign = Workspace::create(['name' => 'Foreign workspace', 'slug' => 'foreign']);
        $url = '/api/v1/workspaces/'.$this->workspace->id.'/agents';

        // Duplicate names make a stable ID tie-breaker observable at a page boundary.
        $first = $this->agent($this->workspace, 'same-name-a');
        $second = $this->agent($this->workspace, 'same-name-b');
        $this->agent($foreign, 'foreign-agent');
        $this->actingAs($viewer)->withSession(['current_workspace_id' => $foreign->id]);

        $page = $this->assertOpenApi($this->getJson($url.'?limit=1'), 'GET', self::PATH, 200)
            ->assertJsonCount(1, 'data')
            ->assertJsonPath('data.0.id', $first->id)
            ->assertJsonPath('data.0.workspace_id', $this->workspace->id)
            ->assertJsonPath('data.0.has_computer', false)
            ->assertJsonPath('data.0.current_task', null)
            ->assertJsonPath('meta.prev_cursor', null)
            ->assertJsonPath('meta.has_more', true);
        $next = $page->json('meta.next_cursor');
        $secondPage = $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$next), 'GET', self::PATH, 200)
            ->assertJsonPath('data.0.id', $second->id)
            ->assertJsonPath('meta.next_cursor', null)
            ->assertJsonPath('meta.has_more', false);
        $previous = $secondPage->json('meta.prev_cursor');
        $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$previous), 'GET', self::PATH, 200)
            ->assertExactJson($page->json());

        $this->assertOpenApi($this->getJson($url.'?limit=101'), 'GET', self::PATH, 422)
            ->assertJsonValidationErrors(['limit']);
        $this->assertOpenApi($this->getJson($url.'?cursor=junk'), 'GET', self::PATH, 422)
            ->assertJsonValidationErrors(['cursor']);
    }

    public function test_guest_and_foreign_workspace_access_fail_before_listing_agents(): void
    {
        $workspace = $this->workspace;
        $url = '/api/v1/workspaces/'.$workspace->id.'/agents';
        $this->assertOpenApi($this->getJson($url), 'GET', self::PATH, 401);

        $this->actingAs(User::factory()->create(['id' => Str::uuid()->toString()]));
        $foreign = Workspace::create(['name' => 'Unavailable workspace', 'slug' => 'unavailable']);
        $this->agent($foreign, 'hidden-agent');

        // A legacy selection/header and the human-readable slug cannot resolve v1 tenants.
        $this->withSession(['current_workspace_id' => $foreign->id]);
        foreach ([$foreign->id, $workspace->slug] as $unreachable) {
            $request = $this->getJson('/api/v1/workspaces/'.$unreachable.'/agents', ['X-Workspace-Id' => $workspace->id]);
            $this->assertOpenApi($request, 'GET', self::PATH, 404)->assertJsonPath('code', 'not_found');
        }
    }

    private function agent(Workspace $workspace, string $id): User
    {
        return User::factory()->agent('writer')->create([
            'id' => $id,
            'name' => 'Writer',
            'workspace_id' => $workspace->id,
            'status' => 'idle',
        ]);
    }
}
