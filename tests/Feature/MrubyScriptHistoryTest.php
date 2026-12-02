<?php

namespace Tests\Feature;

use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Archived source stays exact and workspace-owned; loading is not admission. */
class MrubyScriptHistoryTest extends TestCase
{
    use RefreshDatabase;

    private function routine(): Routine
    {
        return Routine::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'name' => 'Source history', 'kind' => 'script',
            'agent_id' => User::factory()->agent()->create()->id,
            'created_by_id' => User::factory()->create()->id,
            'script' => "  local legacy = true\n", 'is_active' => false,
            'cron_expression' => '0 9 * * *', 'timezone' => 'UTC',
        ]);
    }

    public function test_metadata_is_paged_and_only_selected_revision_exposes_exact_source(): void
    {
        $routine = $this->routine();
        for ($i = 0; $i < 22; $i++) {
            $routine->update(['script' => "  legacy revision {$i}\n"]);
        }
        $url = "/api/v1/workspaces/{$this->workspace->id}/routines/{$routine->id}/script-revisions";
        $page = $this->actingAs(User::factory()->create())->getJson($url.'?limit=20')->assertOk()
            ->assertJsonCount(20, 'data')->assertJsonMissingPath('data.0.source');
        $lastPage = $this->getJson($url.'?limit=20&cursor='.urlencode($page->json('meta.next_cursor')))
            ->assertOk()->assertJsonCount(3, 'data')->assertJsonPath('meta.has_more', false);
        $revisions = [...$page->json('data'), ...$lastPage->json('data')];
        $this->assertCount(23, array_unique(array_column($revisions, 'id')));
        foreach ($revisions as $revision) {
            $this->assertArrayNotHasKey('source', $revision);
        }
        $original = DB::table('routine_script_revisions')->where('routine_id', $routine->id)
            ->where('source_digest', hash('sha256', "  local legacy = true\n"))->first();

        $this->getJson($url.'/'.$original->id)->assertOk()->assertJsonPath('source', "  local legacy = true\n");
        $this->assertNull($routine->fresh()->script_runtime);
        $this->assertFalse($routine->fresh()->is_active);
    }

    public function test_another_workspace_cannot_read_source_or_revision_metadata(): void
    {
        $routine = $this->routine();
        $revision = DB::table('routine_script_revisions')->where('routine_id', $routine->id)->first();
        $user = User::factory()->create();
        $other = Workspace::create(['name' => 'Other', 'slug' => 'other', 'owner_id' => $user->id]);
        WorkspaceMember::create([
            'workspace_id' => $other->id, 'user_id' => $user->id, 'role' => 'owner',
        ]);
        $url = "/api/v1/workspaces/{$other->id}/routines/{$routine->id}/script-revisions";

        $this->actingAs($user)->getJson($url)->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->getJson($url.'/'.$revision->id)->assertNotFound()->assertJsonPath('code', 'not_found');
    }
}
