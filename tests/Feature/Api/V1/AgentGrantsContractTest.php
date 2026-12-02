<?php

namespace Tests\Feature\Api\V1;

use App\Agents\Tools\ToolRegistry;
use App\Models\AgentPermission;
use App\Models\Channel;
use App\Models\Document;
use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Tests\TestCase;

/** The overview and scoped replacements expose the grants actually used by the runtime. */
class AgentGrantsContractTest extends TestCase
{
    use RefreshDatabase;

    private string $base;

    private User $agent;

    protected function setUp(): void
    {
        parent::setUp();
        $this->actingAs(User::factory()->create());
        $this->agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id, 'agent_type' => 'coder']);
        $this->base = "/api/v1/workspaces/{$this->workspace->id}/agents/{$this->agent->id}";
    }

    public function test_overview_returns_effective_tools_and_access_grants(): void
    {
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id]);
        $folder = $this->folder('Drafts');
        $this->grant('tool', 'send_channel_message', 'deny');
        $this->grant('channel', $channel->id);
        $this->grant('folder', $folder->id);

        $response = $this->getJson("$this->base/overview")->assertOk()
            ->assertJsonPath('grants.channel_ids', [$channel->id])
            ->assertJsonPath('grants.document_folder_ids', [$folder->id])
            ->assertJsonMissingPath('behavior_mode')->assertJsonMissingPath('behaviorMode');
        $tools = $response->json('tools');
        $this->assertCount(count(app(ToolRegistry::class)->getAllToolsMeta($this->agent)), $tools);
        $this->assertFalse(collect($tools)->firstWhere('id', 'send_channel_message')['enabled']);

        $human = User::factory()->create();
        $this->getJson("/api/v1/workspaces/{$this->workspace->id}/agents/{$human->id}/overview")
            ->assertNotFound()->assertJsonPath('code', 'not_found');
    }

    public function test_tool_replacement_validates_input_and_replaces_overrides(): void
    {
        $this->grant('tool', 'send_channel_message', 'deny');
        $url = "$this->base/grants/tools";
        $this->putJson($url, ['grants' => [['scope_key' => 'search_documents']]])
            ->assertUnprocessable()->assertJsonPath('code', 'validation_failed')
            ->assertJsonValidationErrors(['grants.0.permission', 'grants.0.requires_approval']);
        $this->assertDatabaseHas('agent_permissions', ['agent_id' => $this->agent->id, 'scope_key' => 'send_channel_message', 'permission' => 'deny']);

        $this->putJson($url, ['grants' => [
            ['scope_key' => 'search_documents', 'permission' => 'allow', 'requires_approval' => true],
            ['scope_key' => 'create_task_step', 'permission' => 'deny', 'requires_approval' => false],
        ]])->assertNoContent();

        $grants = AgentPermission::forAgent($this->agent->id)->tools()->get()->keyBy('scope_key');
        $this->assertEqualsCanonicalizing(['search_documents', 'create_task_step'], $grants->keys()->all());
        $this->assertSame('allow', $grants['search_documents']->permission);
        $this->assertTrue($grants['search_documents']->requires_approval);
        $this->assertSame('deny', $grants['create_task_step']->permission);
        $this->assertFalse($grants['create_task_step']->requires_approval);
    }

    public function test_channel_grants_can_be_set_and_cleared(): void
    {
        $first = Channel::factory()->create(['workspace_id' => $this->workspace->id]);
        $second = Channel::factory()->create(['workspace_id' => $this->workspace->id]);
        $url = "$this->base/grants/channels";
        $this->putJson($url, ['keys' => [$first->id, $second->id]])->assertNoContent();
        $this->assertEqualsCanonicalizing([$first->id, $second->id], AgentPermission::forAgent($this->agent->id)->channels()->pluck('scope_key')->all());
        $this->assertEqualsCanonicalizing([$first->id, $second->id], $this->getJson("$this->base/overview")->assertOk()->json('grants.channel_ids'));

        $this->putJson($url, ['keys' => []])->assertNoContent();
        $this->assertSame(0, AgentPermission::forAgent($this->agent->id)->channels()->count());
        $this->getJson("$this->base/overview")->assertOk()->assertJsonPath('grants.channel_ids', []);
    }

    public function test_document_folder_grants_can_be_set_and_replaced(): void
    {
        $previous = $this->folder('Previous');
        $next = $this->folder('Next');
        $url = "$this->base/grants/document-folders";

        foreach ([$previous, $next] as $folder) {
            $this->putJson($url, ['keys' => [$folder->id]])->assertNoContent();
            $this->assertSame([$folder->id], AgentPermission::forAgent($this->agent->id)->folders()->pluck('scope_key')->all());
            $this->getJson("$this->base/overview")->assertOk()->assertJsonPath('grants.document_folder_ids', [$folder->id]);
        }
    }

    private function folder(string $title): Document
    {
        return Document::factory()->create(['workspace_id' => $this->workspace->id, 'title' => $title, 'is_folder' => true]);
    }

    private function grant(string $scope, string $key, string $permission = 'allow'): void
    {
        AgentPermission::create([
            'id' => (string) Str::uuid(), 'agent_id' => $this->agent->id,
            'scope_type' => $scope, 'scope_key' => $key, 'permission' => $permission, 'requires_approval' => false,
        ]);
    }
}
