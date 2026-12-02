<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Authorization\Application\ApprovalResolutionDenied;
use App\Domain\Authorization\Application\OnBehalfOf;
use App\Models\ApprovalRequest;
use App\Models\DataTable;
use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceEvent;
use App\Models\WorkspaceFile;
use App\Services\ApprovalExecutionService;
use App\Services\FileSystemService;
use Illuminate\Contracts\Filesystem\Filesystem;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Mockery;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the workspace purge contract and its Work replay through the public routes. */
final class GovernedPurgeContractTest extends TestCase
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
        $this->workspace->update(['owner_id' => $this->requester->id]);
        $this->actingAs($this->requester);
        Storage::fake('local');
    }

    public static function presetsAndAreas(): iterable
    {
        foreach (['personal', 'team', 'company'] as $preset) {
            foreach (['files' => 'file', 'tables' => 'table', 'routines' => 'routine'] as $area => $subject) {
                yield "$preset $area" => [$preset, $area, $subject];
            }
        }
    }

    #[DataProvider('presetsAndAreas')]
    public function test_purge_respects_preset_and_executes_once(string $preset, string $area, string $subject): void
    {
        $this->workspace->update(['governance_preset' => $preset]);
        $record = $this->trashed($area);
        $key = (string) Str::uuid();

        if ($preset === 'personal') {
            $this->purge($record, $area, 204, $key);
            $this->assertDatabaseCount('approval_requests', 0);
            $this->purge($record, $area, 204, $key);
            $this->purge($record, $area, 404);
        } else {
            // Different keys still converge on a single approval for this
            // deletion. The same key returns the exact committed response.
            $response = $this->purge($record, $area, 202, $key)
                ->assertJsonPath('approval.type', 'purge')
                ->assertJsonPath('approval.status', 'pending')
                ->assertJsonPath('approval.requester_id', $this->requester->id)
                ->assertJsonPath('approval.purge.area', $area)
                ->assertJsonPath('approval.purge.item_id', $record->id)
                ->assertJsonPath('approval.purge.item_count', 1)
                ->assertJsonMissingPath('approval.tool_execution_context');
            $approval = $response->json('approval.id');
            $response->assertJsonPath('decision_url', $this->url('/approvals/'.$approval.'/decide'));
            $this->purge($record, $area, 202, $key)->assertExactJson($response->json());
            $this->purge($record, $area, 202)->assertJsonPath('approval.id', $approval);
            $this->assertDatabaseCount('approval_requests', 1);
            $this->assertSoftDeleted($record);
            $this->decide($approval, 'approved', 403)->assertJsonPath('code', 'approval_self_resolution_forbidden');

            $approver = User::factory()->create();
            $this->actingAs($approver);
            $approved = $this->decide($approval, 'approved', 200)
                ->assertJsonPath('status', 'approved')
                ->assertJsonPath('responder_id', $approver->id)
                ->assertJsonPath('purge.can_retry', false);
            $this->assertIsString($approved->json('purge.completed_at'));
            $this->decide($approval, 'approved', 409);
            $this->actingAs($this->requester);
            $this->purge($record, $area, 202, $key)->assertExactJson($response->json());
        }

        $this->assertDatabaseMissing($record->getTable(), ['id' => $record->id]);
        $this->assertDatabaseHas('workspace_events', ['type' => $subject.'.purge', 'subject' => $record->id, 'actor_id' => $this->requester->id]);
        $this->assertSame(1, WorkspaceEvent::where('type', $subject.'.purge')->where('subject', $record->id)->count());
        $this->assertDatabaseHas('authorization_ledger_entries', ['action' => 'trash.purged', 'resource_id' => $record->id, 'actor_id' => $this->requester->id]);
    }

    public static function rejectedAndExpired(): iterable
    {
        foreach (['personal', 'team', 'company'] as $preset) {
            yield "$preset rejected" => [$preset, false];
            yield "$preset expired" => [$preset, true];
        }
    }

    #[DataProvider('rejectedAndExpired')]
    public function test_rejected_and_expired_approvals_leave_trash_untouched(string $preset, bool $expired): void
    {
        // Personal issues no new approvals, but a request from an earlier
        // Team preset can still be rejected or age out after a preset change.
        $this->workspace->update(['governance_preset' => $preset === 'personal' ? 'team' : $preset]);
        $table = $this->trashed('tables');
        $key = (string) Str::uuid();
        $approval = $this->purge($table, 'tables', 202, $key)->json('approval.id');
        $this->workspace->update(['governance_preset' => $preset]);
        $this->actingAs(User::factory()->create());

        if ($expired) {
            $this->travel(24)->hours();
            $this->readApproval($approval)->assertJsonPath('status', 'expired')->assertJsonPath('can_resolve', false);
            $this->getJson($this->url('/approvals?status=pending'))->assertJsonCount(0, 'data');
            $this->getJson($this->url('/approvals?status=expired&type=purge'))->assertJsonPath('data.0.id', $approval);
            $this->getJson($this->url('/approvals/counts'))->assertJsonPath('expired', 1);
            $this->decide($approval, 'approved', 409);
        } else {
            $this->decide($approval, 'rejected', 200)->assertJsonPath('status', 'rejected');
            $this->decide($approval, 'approved', 409);
            $this->actingAs($this->requester);
            $this->purge($table, 'tables', 202, $key)->assertJsonPath('approval.id', $approval);
        }

        $this->assertSoftDeleted($table);
        $this->assertDatabaseMissing('workspace_events', ['type' => 'table.purge', 'subject' => $table->id]);
        $this->assertDatabaseMissing('authorization_ledger_entries', ['action' => 'trash.purged', 'resource_id' => $table->id]);
    }

    public function test_replay_checks_original_requester_and_principal_and_never_uses_approver_access(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        $table = $this->trashed('tables');
        $principal = User::factory()->create();
        $this->workspace->members()->attach($principal->id, ['id' => (string) Str::uuid(), 'role' => 'member']);
        $approval = app(OnBehalfOf::class)->runAs($principal->id, fn () => $this->purge($table, 'tables', 202))->json('approval.id');
        $this->actingAs(User::factory()->create());

        $this->workspace->members()->updateExistingPivot($principal->id, ['role' => 'viewer']);
        $this->decide($approval, 'approved', 403)->assertJsonPath('code', 'role_read_only');
        $this->assertSoftDeleted($table);
        $this->workspace->members()->updateExistingPivot($principal->id, ['role' => 'member']);
        $this->workspace->update(['owner_id' => null]);
        $this->workspace->members()->updateExistingPivot($this->requester->id, ['role' => 'viewer']);
        $this->decide($approval, 'approved', 403)->assertJsonPath('code', 'role_read_only');
        $this->assertSoftDeleted($table);

        $this->workspace->members()->updateExistingPivot($this->requester->id, ['role' => 'member']);
        $this->decide($approval, 'approved', 200);
        $this->assertDatabaseHas('authorization_ledger_entries', [
            'action' => 'trash.purged', 'resource_id' => $table->id,
            'actor_id' => $this->requester->id, 'on_behalf_of_id' => $principal->id,
        ]);
        $event = WorkspaceEvent::where('type', 'table.purge')->where('subject', $table->id)->sole();
        $this->assertEquals(['approval_id' => $approval, 'on_behalf_of_id' => $principal->id], $event->payload);
    }

    public function test_approval_and_target_are_workspace_scoped_and_stale_after_retrash(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        $table = $this->trashed('tables');
        $approval = $this->purge($table, 'tables', 202)->json('approval.id');
        $other = Workspace::create(['name' => 'Another', 'slug' => 'another', 'owner_id' => $this->requester->id]);
        $other->members()->attach($this->requester->id, ['id' => (string) Str::uuid(), 'role' => 'owner']);
        $this->purge($table, 'tables', 404, workspace: $other);
        $this->decide($approval, 'approved', 404, workspace: $other);
        $this->getJson($this->url('/approvals/'.$approval, $other))->assertNotFound();

        $this->postJson($this->url('/tables/'.$table->id.'/restore'))->assertNoContent();
        $this->deleteJson($this->url('/tables/'.$table->id))->assertNoContent();
        $second = $this->purge($table, 'tables', 202)->json('approval.id');
        $this->assertNotSame($approval, $second);
        $this->actingAs(User::factory()->create());
        $this->decide($approval, 'approved', 409);
        $this->assertSoftDeleted($table);
        $this->decide($second, 'approved', 200);
    }

    public function test_agent_cannot_resolve_purge_through_the_shared_executor(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        $table = $this->trashed('tables');
        $id = $this->purge($table, 'tables', 202)->json('approval.id');
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);

        try {
            app(ApprovalExecutionService::class)->resolve(ApprovalRequest::findOrFail($id), 'approved', $agent);
            $this->fail('The purge was resolved by an agent.');
        } catch (ApprovalResolutionDenied $denied) {
            $this->assertSame('approval_agent_cannot_resolve', $denied->reason);
        }

        $this->assertSoftDeleted($table);
        $this->readApproval($id)->assertJsonPath('status', 'pending');
    }

    public function test_approval_counts_and_removes_only_the_folder_trash_batch(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        $folder = WorkspaceFile::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id,
            'name' => 'Quarterly files', 'is_folder' => true, 'owner_id' => $this->requester->id,
        ]);
        $child = $this->uploadTo($folder, 'batch.txt');
        $independent = $this->uploadTo($folder, 'independent.txt');
        $this->deleteJson($this->url('/files/'.$independent->id))->assertNoContent();
        $this->deleteJson($this->url('/files/'.$folder->id))->assertNoContent();

        // The independently trashed child must be preserved, including
        // its bytes, even though its former parent is in the batch.
        $approval = $this->purge($folder, 'files', 202)
            ->assertJsonPath('approval.purge.item_name', 'Quarterly files')
            ->assertJsonPath('approval.purge.item_count', 2)
            ->json('approval.id');
        $this->actingAs(User::factory()->create());
        $this->decide($approval, 'approved', 200);
        $this->assertDatabaseMissing('workspace_files', ['id' => $child->id]);
        $this->assertSoftDeleted($independent);
        Storage::disk('local')->assertMissing($child->storage_path);
        Storage::disk('local')->assertExists($independent->storage_path);
    }

    public function test_team_file_retry_keeps_the_approved_claim_and_blocks_restore(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        /** @var WorkspaceFile $file */
        $file = $this->trashed('files');
        $approval = $this->purge($file, 'files', 202)->json('approval.id');
        $this->actingAs(User::factory()->create());

        $url = $this->url('/approvals/'.$approval.'/decide');
        $this->postJson($url, ['decision' => 'approved', 'scope' => 'run'])->assertUnprocessable()
            ->assertJsonPath('errors.scope.0', 'This approval cannot create that exception.');
        $this->readApproval($approval)->assertJsonPath('status', 'pending');
        $this->assertDatabaseCount('policy_grants', 0);

        $disk = Mockery::mock(Filesystem::class);
        $disk->shouldReceive('delete')->once()->with($file->storage_path)->andReturnFalse();
        $this->mock(FileSystemService::class)->shouldReceive('getDiskForFile')->once()->andReturn($disk);
        $this->decide($approval, 'approved', 500);
        $this->readApproval($approval)->assertJsonPath('status', 'approved')->assertJsonPath('purge.can_retry', true);
        $this->postJson($this->url('/files/'.$file->id.'/restore'))->assertConflict();
        $this->decide($approval, 'rejected', 409);
        $this->postJson($url, ['decision' => 'approved', 'scope' => 'run'])->assertConflict();
        $this->assertDatabaseMissing('workspace_events', ['type' => 'file.purge', 'subject' => $file->id]);

        app()->forgetInstance(FileSystemService::class);
        $file->refresh()->forceFill(['deleted_at' => now()->subDays(31)])->save();
        $this->workspace->update(['governance_preset' => 'personal']);
        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->assertSoftDeleted($file);

        $this->postJson($url, ['decision' => 'approved', 'scope' => 'once'])->assertOk()
            ->assertJsonPath('purge.can_retry', false);
        $this->decide($approval, 'approved', 409);
        Storage::disk('local')->assertMissing($file->storage_path);
    }

    #[DataProvider('presetsAndAreas')]
    public function test_retention_purges_or_flags_expired_entries_idempotently(string $preset, string $area, string $subject): void
    {
        $this->workspace->update(['governance_preset' => $preset]);
        $recent = $this->trashed($area);
        $old = $this->trashed($area);
        $old->forceFill(['deleted_at' => now()->subDays(30)])->save();
        if ($preset !== 'personal') {
            $approval = $this->purge($old, $area, 202)->json('approval.id');
            $this->travel(25)->hours();
        }

        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->assertSoftDeleted($recent);
        $trash = $this->assertOpenApi($this->getJson($this->url('/'.$area.'/trash')), 'GET', '/workspaces/{workspace}/'.$area.'/trash', 200);
        $entries = collect($trash->json('data'))->keyBy('id');
        $this->assertFalse($entries[$recent->id]['expired_awaiting_purge_approval']);
        if ($preset === 'personal') {
            $this->assertDatabaseMissing($old->getTable(), ['id' => $old->id]);
            $this->assertSame(1, WorkspaceEvent::where('type', $subject.'.purge')->where('subject', $old->id)->where('actor_type', 'system')->count());
        } else {
            $this->assertSoftDeleted($old);
            $this->assertTrue($entries[$old->id]['expired_awaiting_purge_approval']);
            $this->assertNull($entries[$old->id]['purge_approval_id']);
            $this->assertDatabaseHas('approval_requests', ['id' => $approval, 'status' => 'expired']);
            $this->assertDatabaseCount('approval_requests', 1);
            $this->purge($old, $area, 202)->assertJsonPath('approval.status', 'pending');
        }
    }

    public function test_personal_retention_can_finish_an_old_direct_claim_after_rejection(): void
    {
        $this->workspace->update(['governance_preset' => 'team']);
        $file = $this->trashed('files');
        $file->forceFill(['deleted_at' => now()->subDays(31), 'purge_started_at' => now()->subDays(1)])->save();
        // An interrupted Personal purge can enter Team review after a preset
        // change. A rejected request never owns the pre-existing claim.
        $approval = $this->purge($file, 'files', 202)->json('approval.id');
        $this->actingAs(User::factory()->create());
        $this->decide($approval, 'rejected', 200);
        $this->assertSoftDeleted($file);

        $this->workspace->update(['governance_preset' => 'personal']);
        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->assertDatabaseMissing('workspace_files', ['id' => $file->id]);
        $this->assertDatabaseHas('workspace_events', ['type' => 'file.purge', 'subject' => $file->id, 'actor_type' => 'system']);
        $this->readApproval($approval)->assertJsonPath('status', 'rejected');
    }

    public function test_purge_requires_an_idempotency_key(): void
    {
        $table = $this->trashed('tables');
        $this->assertOpenApi($this->deleteJson($this->url('/tables/'.$table->id.'/purge')), 'DELETE', '/workspaces/{workspace}/tables/{table}/purge', 422)
            ->assertJsonValidationErrors('idempotency_key');
        $this->assertSoftDeleted($table);
    }

    private function uploadTo(WorkspaceFile $folder, string $name): WorkspaceFile
    {
        $id = $this->post($this->url('/files'), [
            'file' => UploadedFile::fake()->createWithContent($name, 'fixture'),
            'folder_id' => $folder->id,
        ], ['Idempotency-Key' => (string) Str::uuid()])->assertCreated()->json('id');

        return WorkspaceFile::findOrFail($id);
    }

    private function trashed(string $area): DataTable|Routine|WorkspaceFile
    {
        $common = ['workspace_id' => $this->workspace->id, 'name' => 'Outdated '.Str::random(8)];
        $record = match ($area) {
            'tables' => DataTable::create($common),
            'routines' => Routine::create($common + ['id' => (string) Str::uuid(), 'instructions' => 'Testing', 'cron_expression' => '0 12 * * *', 'timezone' => 'UTC']),
            'files' => WorkspaceFile::create($common + [
                'id' => (string) Str::uuid(), 'owner_id' => $this->requester->id, 'is_folder' => false, 'storage_path' => 'testing/'.Str::uuid().'.txt',
            ]),
        };
        if ($record instanceof WorkspaceFile) {
            Storage::disk('local')->put($record->storage_path, 'contents');
        }
        $record->delete();

        return $record;
    }

    private function purge(DataTable|Routine|WorkspaceFile $item, string $area, int $status, ?string $key = null, ?Workspace $workspace = null): TestResponse
    {
        return $this->assertOpenApi(
            $this->deleteJson($this->url('/'.$area.'/'.$item->id.'/purge', $workspace), [], ['Idempotency-Key' => $key ?? (string) Str::uuid()]),
            'DELETE', '/workspaces/{workspace}/'.$area.'/{'.rtrim($area, 's').'}/purge', $status,
        );
    }

    private function decide(string $approval, string $decision, int $status, ?Workspace $workspace = null): TestResponse
    {
        return $this->assertOpenApi(
            $this->postJson($this->url('/approvals/'.$approval.'/decide', $workspace), ['decision' => $decision]),
            'POST', '/workspaces/{workspace}/approvals/{approval}/decide', $status,
        );
    }

    private function readApproval(string $id): TestResponse
    {
        return $this->assertOpenApi($this->getJson($this->url('/approvals/'.$id)), 'GET', '/workspaces/{workspace}/approvals/{approval}', 200);
    }

    private function url(string $suffix, ?Workspace $workspace = null): string
    {
        return '/api/v1/workspaces/'.($workspace ?? $this->workspace)->id.$suffix;
    }
}
