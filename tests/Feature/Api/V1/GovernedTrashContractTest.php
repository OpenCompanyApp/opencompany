<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Authorization\Application\ApprovalResolutionDenied;
use App\Domain\Authorization\Application\OnBehalfOf;
use App\Models\ApprovalRequest;
use App\Models\DataTable;
use App\Models\Document;
use App\Models\ListItem;
use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceEvent;
use App\Models\WorkspaceFile;
use App\Services\ApprovalExecutionService;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Checks the v1 contract and transaction boundaries for live trash proposals. */
final class GovernedTrashContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private User $requester;

    protected function setUp(): void
    {
        parent::setUp();

        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
        $this->requester = User::factory()->create();
        $this->workspace->update(['owner_id' => $this->requester->id, 'governance_preset' => 'company']);
        $this->actingAs($this->requester);
    }

    public static function presetsAndTargets(): iterable
    {
        foreach (['personal', 'team', 'company'] as $preset) {
            foreach (['document', 'document folder', 'file', 'file folder', 'table', 'row', 'list item', 'list project', 'routine'] as $area) {
                yield "$preset $area" => [$preset, $area];
            }
        }
    }

    #[DataProvider('presetsAndTargets')]
    public function test_live_delete_respects_preset_and_executes_once(string $preset, string $area): void
    {
        $this->workspace->update(['governance_preset' => $preset]);
        [$record, $template, $path, $subject, $child] = $this->target($area);
        $key = ['Idempotency-Key' => (string) Str::uuid()];
        $delete = fn (int $status, array $headers = []) => $this->assertOpenApi(
            $this->deleteJson($this->url($path), [], $headers), 'DELETE', $this->template($template), $status,
        );

        if ($preset === 'company') {
            $pending = $delete(202, $key)->assertJsonPath('approval.type', 'trash')
                ->assertJsonPath('approval.required_approvals', 1)->assertJsonPath('approval.decisions', [])
                ->assertJsonPath('approval.trash.item_id', $record->id)->assertJsonPath('approval.trash.item_count', $child === null ? 1 : 2)
                ->assertJsonPath('approval.can_resolve', false)->assertJsonMissingPath('approval.tool_execution_context');
            $id = $pending->json('approval.id');
            $pending->assertJsonPath('approval_url', $this->url('/approvals/'.$id))
                ->assertJsonPath('decision_url', $this->url('/approvals/'.$id.'/decide'));
            $delete(202, $key)->assertExactJson($pending->json());
            $delete(202)->assertJsonPath('approval.id', $id);
            $this->assertDatabaseCount('approval_requests', 1);
            $this->assertNotSoftDeleted($record);
            $this->assertDatabaseMissing('workspace_events', ['type' => $subject.'.delete', 'subject' => $record->id]);
            $this->decide($id, 'approved', 403)->assertJsonPath('code', 'approval_self_resolution_forbidden');

            $approver = User::factory()->create();
            $this->actingAs($approver);
            $this->decide($id, 'approved', 200)
                ->assertJsonPath('status', 'approved')->assertJsonPath('decisions.0.actor.id', $approver->id)
                ->assertJsonPath('decisions.0.decision', 'approved');
            $this->decide($id, 'approved', 409);
            $this->actingAs($this->requester);
            $delete(202, $key)->assertExactJson($pending->json());

            $this->assertDatabaseHas('authorization_ledger_entries', [
                'action' => 'trash.moved_to_trash', 'resource_id' => $record->id, 'actor_id' => $this->requester->id,
            ]);
        } else {
            // Callers that do not send a key retain the immediate 204 path.
            $delete(204);
            $this->assertDatabaseCount('approval_requests', 0);
        }

        $this->assertSoftDeleted($record);
        if ($child !== null) {
            $this->assertSoftDeleted($child);
        }
        $this->assertSame(1, WorkspaceEvent::where('type', $subject.'.delete')->where('subject', $record->id)->count());
        $this->assertDatabaseHas('workspace_events', ['type' => $subject.'.delete', 'subject' => $record->id, 'actor_id' => $this->requester->id]);
    }

    public function test_maximum_length_target_name_is_preserved_in_review_scope(): void
    {
        [$record, , $path] = $this->target('table');
        $name = str_repeat('a', 255);
        $record->update(['name' => $name]);

        $pending = $this->deleteJson($this->url($path))->assertAccepted()
            ->assertJsonPath('approval.trash.item_name', $name);
        $this->assertLessThanOrEqual(255, mb_strlen($pending->json('approval.title')));
        $this->assertStringEndsWith(' to trash', $pending->json('approval.title'));
    }

    public function test_rejection_expiry_and_stale_tree_leave_live_records_untouched(): void
    {
        [$record, , $path] = $this->target('file folder');
        $request = fn () => $this->actingAs($this->requester)->deleteJson($this->url($path))->assertAccepted()->json('approval.id');

        $rejected = $request();
        $approver = User::factory()->create();
        $this->actingAs($approver);
        $this->decide($rejected, 'rejected', 200)->assertJsonPath('decisions.0.decision', 'rejected');
        $this->decide($rejected, 'approved', 409);

        $stale = $request();
        $this->file($record->id);
        $this->actingAs($approver);
        $this->decide($stale, 'approved', 409);
        $expires = $request();
        $this->assertNotSame($stale, $expires);
        $this->actingAs($approver);
        $this->travel(24)->hours();
        $this->getJson($this->url('/approvals/'.$expires))->assertOk()->assertJsonPath('status', 'expired')->assertJsonPath('decisions', []);
        $this->decide($expires, 'approved', 409);
        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->assertDatabaseHas('approval_requests', ['id' => $stale, 'status' => 'expired']);
        $this->assertNotSoftDeleted($record);
        $this->assertDatabaseMissing('workspace_events', ['type' => 'file.delete', 'subject' => $record->id]);
    }

    public function test_approval_preserves_identity_and_refuses_agent_and_foreign_workspace_decisions(): void
    {
        [$record, , $path] = $this->target('table');
        $principal = User::factory()->create();
        $this->workspace->members()->attach($principal->id, ['id' => (string) Str::uuid(), 'role' => 'member']);
        $id = app(OnBehalfOf::class)->runAs($principal->id, fn () => $this->deleteJson($this->url($path)))
            ->assertAccepted()->json('approval.id');

        $other = Workspace::create(['name' => 'Elsewhere', 'slug' => 'elsewhere', 'owner_id' => $this->requester->id]);
        $other->members()->attach($this->requester->id, ['id' => (string) Str::uuid(), 'role' => 'owner']);
        $this->deleteJson($this->url($path, $other))->assertNotFound();
        $this->postJson($this->url('/approvals/'.$id.'/decide', $other), ['decision' => 'approved'])->assertNotFound();

        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        try {
            app(ApprovalExecutionService::class)->resolve(ApprovalRequest::findOrFail($id), 'approved', $agent);
            $this->fail('An agent resolved a trash proposal.');
        } catch (ApprovalResolutionDenied $denied) {
            $this->assertSame('approval_agent_cannot_resolve', $denied->reason);
        }

        $this->actingAs(User::factory()->create());
        $this->workspace->members()->updateExistingPivot($principal->id, ['role' => 'viewer']);
        $this->decide($id, 'approved', 403)->assertJsonPath('code', 'role_read_only');
        $this->assertNotSoftDeleted($record);
        $this->workspace->members()->updateExistingPivot($principal->id, ['role' => 'member']);
        $this->decide($id, 'approved', 200);
        $this->assertDatabaseHas('authorization_ledger_entries', [
            'action' => 'trash.moved_to_trash', 'resource_id' => $record->id,
            'actor_id' => $this->requester->id, 'on_behalf_of_id' => $principal->id,
        ]);
        $event = WorkspaceEvent::where('type', 'table.delete')->where('subject', $record->id)->sole();
        $this->assertEquals(['approval_id' => $id, 'on_behalf_of_id' => $principal->id], $event->payload);
    }

    public function test_another_proposal_cannot_retrash_an_item_after_a_same_second_restore(): void
    {
        $this->freezeTime();
        [$table, , $path] = $this->target('table');
        $first = $this->deleteJson($this->url($path))->assertAccepted()->json('approval.id');
        $this->actingAs(User::factory()->create());
        $second = $this->deleteJson($this->url($path))->assertAccepted()->json('approval.id');
        $this->decide($first, 'approved', 200);
        $this->postJson($this->url($path.'/restore'))->assertNoContent();

        $this->actingAs(User::factory()->create());
        $this->decide($second, 'approved', 409);
        $this->assertNotSoftDeleted($table);
        $this->assertDatabaseHas('approval_requests', ['id' => $second, 'status' => 'expired']);
        $this->assertSame(1, WorkspaceEvent::where('type', 'table.delete')->where('subject', $table->id)->count());
    }

    public function test_document_proposals_inherit_sharing_from_every_affected_document(): void
    {
        [, , $path, , $child] = $this->target('document folder');
        $approver = User::factory()->create();
        $viewer = User::factory()->create();
        $child->permissions()->create(['id' => (string) Str::uuid(), 'user_id' => $viewer->id, 'role' => 'viewer']);
        $id = $this->deleteJson($this->url($path))->assertAccepted()->json('approval.id');
        $this->actingAs($approver);
        $this->getJson($this->url('/approvals?type=trash'))->assertOk()->assertJsonCount(0, 'data');
        $this->getJson($this->url('/approvals/counts'))->assertOk()->assertJsonPath('pending', 0);
        $this->getJson($this->url('/approvals/'.$id))->assertNotFound();
        $this->decide($id, 'approved', 404);

        $child->permissions()->create(['id' => (string) Str::uuid(), 'user_id' => $approver->id, 'role' => 'viewer']);
        $this->decide($id, 'approved', 200);
        $this->assertSoftDeleted($child);
    }

    /** @return array{Model, string, string, string, Model|null} */
    private function target(string $area): array
    {
        $child = null;
        $common = ['workspace_id' => $this->workspace->id, 'name' => 'Stock review'];
        if (str_starts_with($area, 'document')) {
            $record = Document::create(['id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
                'title' => 'Reports', 'content' => '', 'author_id' => $this->requester->id, 'is_folder' => $area === 'document folder']);
            if ($record->is_folder) {
                $child = Document::create(['id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
                    'title' => 'Report', 'content' => '', 'author_id' => $this->requester->id, 'parent_id' => $record->id]);
            }

            return [$record, '/documents/{document}', '/documents/'.$record->id, 'document', $child];
        }
        if (str_starts_with($area, 'file')) {
            $record = $this->file(null, $area === 'file folder');
            $child = $record->is_folder ? $this->file($record->id) : null;

            return [$record, '/files/{file}', '/files/'.$record->id, 'file', $child];
        }
        if ($area === 'table' || $area === 'row') {
            $table = DataTable::create($common);
            $path = '/tables/'.$table->id;

            return $area === 'row'
                ? [$row = $table->rows()->create(['data' => []]), '/tables/{table}/rows/{row}', $path.'/rows/'.$row->id, 'table_row', null]
                : [$table, '/tables/{table}', $path, 'table', null];
        }
        if ($area === 'routine') {
            $record = Routine::create($common + ['id' => (string) Str::uuid(), 'instructions' => 'Testing', 'cron_expression' => '0 12 * * *', 'timezone' => 'UTC']);

            return [$record, '/routines/{routine}', '/routines/'.$record->id, 'routine', null];
        }

        $project = ListItem::create(['id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id, 'title' => 'Inbox', 'description' => '', 'is_folder' => true]);
        $item = ListItem::create(['id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id, 'title' => 'Review', 'description' => '', 'parent_id' => $project->id]);
        $record = $area === 'list project' ? $project : $item;

        return [$record, '/list-items/{item}', '/list-items/'.$record->id, 'list_item', $record->is_folder ? $item : null];
    }

    private function file(?string $parent = null, bool $folder = false): WorkspaceFile
    {
        return WorkspaceFile::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'name' => Str::random(8), 'owner_id' => $this->requester->id,
            'parent_id' => $parent, 'is_folder' => $folder,
        ]);
    }

    private function decide(string $id, string $decision, int $status): TestResponse
    {
        return $this->assertOpenApi(
            $this->postJson($this->url('/approvals/'.$id.'/decide'), ['decision' => $decision]),
            'POST', $this->template('/approvals/{approval}/decide'), $status,
        );
    }

    private function url(string $suffix, ?Workspace $workspace = null): string
    {
        return '/api/v1/workspaces/'.($workspace ?? $this->workspace)->id.$suffix;
    }

    private function template(string $suffix): string
    {
        return '/workspaces/{workspace}'.$suffix;
    }
}
