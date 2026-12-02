<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Calendar\Application\FetchCalendarIcs;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Verifies the public files and calendar contract through real workspace middleware. */
class FilesCalendarContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
        Storage::fake('local');
    }

    /** Test every workspace route with a guest, nonmember, and (on writes) a viewer. */
    #[DataProvider('workspaceOperations')]
    public function test_workspace_access(string $method, string $path): void
    {
        $url = preg_replace('/\{[^}]+\}/', '019a1347-a30c-7c31-a654-6d51fc3f1320', $path);
        $this->assertOpenApi($this->json($method, $this->url($url)), $method, self::PREFIX.$path, 401);

        $user = User::factory()->create();
        Auth::forgetGuards();
        $this->actingAs($user, 'web');
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $user->id)->delete();
        $this->assertOpenApi($this->json($method, $this->url($url)), $method, self::PREFIX.$path, 404)
            ->assertJsonPath('code', 'not_found');

        if ($method !== 'GET') {
            WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $user->id, 'role' => 'viewer']);
            $grant = str_ends_with($path, '/download-url');
            $this->assertOpenApi($this->json($method, $this->url($url)), $method, self::PREFIX.$path, $grant ? 404 : 403)
                ->assertJsonPath('code', $grant ? 'not_found' : 'role_read_only');
        }
    }

    public static function workspaceOperations(): iterable
    {
        foreach ([
            '/files' => ['GET', 'POST'],
            '/folders' => ['POST'],
            '/files/{file}' => ['GET', 'PATCH', 'DELETE'],
            '/files/trash' => ['GET'],
            '/files/{file}/restore' => ['POST'],
            '/files/{file}/purge' => ['DELETE'],
            '/files/{file}/copy' => ['POST'],
            '/files/{file}/download' => ['GET'],
            '/files/{file}/download-url' => ['POST'],
            '/storage-disks' => ['GET', 'POST'],
            '/storage-disks/{disk}' => ['GET', 'PATCH', 'DELETE'],
            '/storage-disks/{disk}/make-default' => ['POST'],
            '/storage-disks/{disk}/test-connection' => ['POST'],
            '/calendar/events' => ['GET', 'POST'],
            '/calendar/events/{event}' => ['GET', 'PATCH', 'DELETE'],
            '/calendar/events/{event}/attendees' => ['GET', 'POST'],
            '/calendar/events/{event}/attendees/{attendee}' => ['GET', 'PATCH', 'DELETE'],
            '/calendar/feeds' => ['GET', 'POST'],
            '/calendar/feeds/{feed}' => ['GET', 'PATCH', 'DELETE'],
            '/calendar/export' => ['GET'],
            '/calendar/import-file' => ['POST'],
            '/calendar/import-url' => ['POST'],
        ] as $path => $methods) {
            foreach ($methods as $method) {
                yield "$method $path" => [$method, $path];
            }
        }
    }

    public function test_folder_ensure_returns_current_status_and_preserves_original_replay(): void
    {
        $this->actAsOwner();
        $body = ['name' => 'Root'];
        $key = ['Idempotency-Key' => (string) Str::uuid()];
        $created = $this->assertOpenApi($this->postJson($this->url('/folders'), $body, $key), 'POST', self::PREFIX.'/folders', 201);
        $this->contract('POST', '/folders', 200, $body)->assertExactJson($created->json());
        $this->assertOpenApi($this->postJson($this->url('/folders'), $body, $key), 'POST', self::PREFIX.'/folders', 201)
            ->assertExactJson($created->json());
        $this->assertDatabaseCount('workspace_files', 1);
    }

    public function test_file_lifecycle_and_download_capability(): void
    {
        $this->actAsOwner();
        $folder = $this->contract('POST', '/folders', 201, ['name' => 'Projects'])
            ->assertJsonPath('kind', 'folder')->json('id');
        $upload = $this->post($this->url('/files'), [
            'file' => UploadedFile::fake()->createWithContent('note.txt', 'Hello'),
            'folder_id' => $folder,
        ], ['Idempotency-Key' => (string) Str::uuid()]);
        $file = $this->assertOpenApi($upload, 'POST', self::PREFIX.'/files', 201)
            ->assertJsonPath('folder_id', $folder)->assertJsonPath('size_bytes', 5)->json();
        $id = $file['id'];

        $this->contract('GET', '/files', 200, actual: "/files?folder_id={$folder}&search=note")
            ->assertJsonPath('data.0.id', $id);
        $this->contract('GET', '/files/{file}', 200, actual: "/files/{$id}")
            ->assertJsonPath('name', 'note.txt');
        $this->contract('PATCH', '/files/{file}', 200, ['name' => 'renamed.txt', 'description' => 'A note'], "/files/{$id}")
            ->assertJsonPath('name', 'renamed.txt')->assertJsonPath('description', 'A note');
        $this->contract('PATCH', '/files/{file}', 422, ['folder_id' => $folder], "/files/{$folder}")
            ->assertJsonValidationErrors(['folder_id']);

        $copy = $this->contract('POST', '/files/{file}/copy', 201, ['folder_id' => null], "/files/{$id}/copy");
        $this->assertNotSame($id, $copy->json('id'));
        $this->assertCursor('/files', '/files');
        $this->assertOpenApi($this->get($file['download_url']), 'GET', self::PREFIX.'/files/{file}/download', 200)
            ->assertStreamedContent('Hello');

        $signed = $this->contract('POST', '/files/{file}/download-url', 200, actual: "/files/{$id}/download-url")->json('url');
        $this->assertOpenApi($this->get($signed), 'GET', '/file-downloads/{tenant}/{file}/{version}', 200)
            ->assertStreamedContent('Hello');
        $model = WorkspaceFile::query()->findOrFail($id);
        Storage::disk('local')->put($model->storage_path, 'Replaced');
        $this->assertOpenApi($this->get($signed), 'GET', '/file-downloads/{tenant}/{file}/{version}', 404);
        $this->travel(6)->minutes();
        $this->assertOpenApi($this->get($signed), 'GET', '/file-downloads/{tenant}/{file}/{version}', 403);
        $this->travelBack();

        // Child trash created first is independent of the folder batch.
        $independent = $this->post($this->url('/files'), [
            'file' => UploadedFile::fake()->createWithContent('independent.txt', 'Keep me'),
            'folder_id' => $folder,
        ], ['Idempotency-Key' => (string) Str::uuid()])->assertCreated()->json('id');
        $independentFile = WorkspaceFile::query()->findOrFail($independent);
        $this->contract('DELETE', '/files/{file}', 204, actual: "/files/{$independent}");
        $this->contract('DELETE', '/files/{file}', 204, actual: "/files/{$folder}");
        $this->assertSoftDeleted($model);
        Storage::disk('local')->assertExists($model->storage_path);
        $trash = $this->contract('GET', '/files/trash', 200, actual: '/files/trash?limit=1')
            ->assertJsonPath('meta.has_more', true);
        $next = $this->contract('GET', '/files/trash', 200, actual: '/files/trash?cursor='.$trash->json('meta.next_cursor'));
        $this->assertEqualsCanonicalizing([$folder, $independent], [$trash->json('data.0.id'), $next->json('data.0.id')]);
        $this->contract('GET', '/files/{file}/download', 404, actual: "/files/{$id}/download");
        $this->contract('POST', '/files/{file}/restore', 404, actual: "/files/{$id}/restore");
        $this->contract('POST', '/files/{file}/restore', 409, actual: "/files/{$independent}/restore");
        $this->contract('POST', '/files/{file}/restore', 204, actual: "/files/{$folder}/restore");
        $this->contract('GET', '/files/{file}/download', 200, actual: "/files/{$id}/download")
            ->assertStreamedContent('Replaced');
        $this->assertSoftDeleted($independentFile);

        $this->contract('DELETE', '/files/{file}/purge', 404, actual: "/files/{$folder}/purge");
        $this->contract('DELETE', '/files/{file}', 204, actual: "/files/{$folder}");
        $this->contract('DELETE', '/files/{file}/purge', 204, actual: "/files/{$folder}/purge");
        $this->assertDatabaseMissing('workspace_files', ['id' => $id]);
        Storage::disk('local')->assertMissing($model->storage_path);
        Storage::disk('local')->assertExists($independentFile->storage_path);
        $this->contract('POST', '/files/{file}/restore', 204, actual: "/files/{$independent}/restore");
        $this->contract('GET', '/files/{file}', 200, actual: "/files/{$independent}")->assertJsonPath('folder_id', null);
    }

    public function test_file_purge_requires_the_preset_gate_and_uses_the_path_workspace(): void
    {
        $actor = $this->actAsOwner();
        $this->workspace->update(['governance_preset' => 'team']);
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $actor->id)->update(['role' => 'member']);
        $id = $this->post($this->url('/files'), ['file' => UploadedFile::fake()->createWithContent('private.txt', 'Private')], ['Idempotency-Key' => (string) Str::uuid()])
            ->assertCreated()->json('id');
        $file = WorkspaceFile::findOrFail($id);
        $this->contract('DELETE', '/files/{file}', 204, actual: "/files/{$id}");
        $this->contract('DELETE', '/files/{file}/purge', 202, actual: "/files/{$id}/purge")
            ->assertJsonPath('approval.type', 'purge');
        $this->assertSoftDeleted($file);
        Storage::disk('local')->assertExists($file->storage_path);
        $this->assertDatabaseHas('authorization_ledger_entries', ['action' => 'trash.purge', 'resource_id' => $id, 'effect' => 'approval_required']);

        $foreign = Workspace::create(['name' => 'Other', 'slug' => 'other']);
        WorkspaceMember::create(['workspace_id' => $foreign->id, 'user_id' => $actor->id, 'role' => 'admin']);
        $this->contract('GET', '/files/trash', 200, workspace: $foreign)->assertJsonCount(0, 'data');
        $this->contract('POST', '/files/{file}/restore', 404, actual: "/files/{$id}/restore", workspace: $foreign);
        $this->contract('DELETE', '/files/{file}/purge', 404, actual: "/files/{$id}/purge", workspace: $foreign);
    }

    public function test_partial_purge_keeps_the_batch_retryable_and_blocks_restore(): void
    {
        $this->actAsOwner();
        $id = $this->post($this->url('/files'), ['file' => UploadedFile::fake()->createWithContent('retry.txt', 'Retry')], ['Idempotency-Key' => (string) Str::uuid()])
            ->assertCreated()->json('id');
        $file = WorkspaceFile::findOrFail($id);
        $this->contract('DELETE', '/files/{file}', 204, actual: "/files/{$id}");

        $disk = \Mockery::mock(\Illuminate\Contracts\Filesystem\Filesystem::class);
        $disk->shouldReceive('delete')->once()->with($file->storage_path)->andReturnFalse();
        $this->mock(\App\Services\FileSystemService::class)->shouldReceive('getDiskForFile')->once()->andReturn($disk);

        $this->contract('DELETE', '/files/{file}/purge', 500, actual: "/files/{$id}/purge");
        $this->contract('GET', '/files/trash', 200)->assertJsonPath('data.0.purge_in_progress', true);
        $this->contract('POST', '/files/{file}/restore', 409, actual: "/files/{$id}/restore");
        $this->assertDatabaseMissing('workspace_events', ['type' => 'file.purge', 'subject' => $id]);

        app()->forgetInstance(\App\Services\FileSystemService::class);
        $this->contract('DELETE', '/files/{file}/purge', 204, actual: "/files/{$id}/purge");
        Storage::disk('local')->assertMissing($file->storage_path);
        $this->assertDatabaseHas('workspace_events', ['type' => 'file.purge', 'subject' => $id]);
    }

    public function test_disk_management_is_authorized_and_keeps_configuration_private(): void
    {
        $owner = $this->actAsOwner();
        $a = $this->contract('POST', '/storage-disks', 201, ['name' => 'Main', 'driver' => 'local'])
            ->assertJsonPath('is_default', true)->json('id');
        $b = $this->contract('POST', '/storage-disks', 201, ['name' => 'Other', 'driver' => 'local', 'config' => ['password' => 'write-only-value']])
            ->assertJsonMissingPath('config')->json('id');

        $this->assertCursor('/storage-disks', '/storage-disks');
        $this->contract('POST', '/storage-disks/{disk}/test-connection', 204, actual: "/storage-disks/{$a}/test-connection");
        $this->contract('POST', '/storage-disks/{disk}/make-default', 204, actual: "/storage-disks/{$b}/make-default");
        $this->contract('POST', '/storage-disks/{disk}/make-default', 204, actual: "/storage-disks/{$b}/make-default");
        $this->contract('GET', '/storage-disks/{disk}', 200, actual: "/storage-disks/{$b}")->assertJsonPath('is_default', true);
        $this->contract('PATCH', '/storage-disks/{disk}', 409, ['enabled' => false], "/storage-disks/{$b}");
        $this->contract('PATCH', '/storage-disks/{disk}', 200, ['enabled' => false], "/storage-disks/{$a}")
            ->assertJsonPath('enabled', false);
        $this->contract('DELETE', '/storage-disks/{disk}', 204, actual: "/storage-disks/{$a}");

        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $owner->id)->update(['role' => 'member']);
        $this->contract('POST', '/storage-disks', 403, ['name' => 'Denied', 'driver' => 'local']);
    }

    public function test_storage_connection_policy_keeps_settings_permission_and_workspace_scope(): void
    {
        $owner = $this->actAsOwner();
        $disk = $this->contract('POST', '/storage-disks', 201, [
            'name' => 'Private destination', 'driver' => 'sftp',
            'config' => ['host' => '127.0.0.1', 'username' => 'fixture-user', 'password' => 'fixture-password'],
        ])->json('id');
        $spec = '/storage-disks/{disk}/test-connection';
        $path = "/storage-disks/{$disk}/test-connection";
        $this->contract('POST', $spec, 422, actual: $path)->assertJsonValidationErrors(['disk'])
            ->assertDontSee('fixture-password');

        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'storage-test-foreign', 'owner_id' => $owner->id]);
        WorkspaceMember::create(['workspace_id' => $foreign->id, 'user_id' => $owner->id, 'role' => 'owner']);
        $this->contract('POST', $spec, 404, actual: $path, workspace: $foreign);

        $member = User::factory()->create();
        $this->actingAs($member);
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $member->id)->update(['role' => 'member']);
        $this->contract('POST', $spec, 403, actual: $path);
    }

    public function test_occurrence_cursors_reject_impossible_dates_and_missing_keys(): void
    {
        $this->actAsOwner();
        $path = '/calendar/events?starts_at=2026-02-01T00:00:00Z&ends_at=2026-03-01T00:00:00Z';
        foreach (['2026-02-30 10:00:00', '0000-02-10 10:00:00', null] as $start) {
            $cursor = new \Illuminate\Pagination\Cursor(['id' => (string) Str::uuid(), 'start_at' => $start]);
            $this->contract('GET', '/calendar/events', 422, actual: $path.'&cursor='.$cursor->encode())
                ->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors(['cursor']);
        }
    }

    public function test_calendar_windows_rsvps_and_feed_revocation(): void
    {
        $user = $this->actAsOwner();
        $event = $this->contract('POST', '/calendar/events', 201, [
            'title' => 'Standup', 'start_at' => '2026-12-01T10:00:00+01:00', 'recurrence_rule' => '0 9 * * *',
        ])->assertJsonPath('start_at', '2026-12-01T09:00:00.000000Z')->json('id');
        $window = '/calendar/events?starts_at=2026-12-01T00:00:00Z&ends_at=2026-12-05T00:00:00Z';
        $this->assertCursor('/calendar/events', $window);
        $this->contract('GET', '/calendar/events/{event}', 200, actual: "/calendar/events/{$event}")
            ->assertJsonPath('is_occurrence', false);
        $this->contract('PATCH', '/calendar/events/{event}', 422, ['end_at' => '2026-11-30T00:00:00Z'], "/calendar/events/{$event}");
        $this->contract('PATCH', '/calendar/events/{event}', 200, ['title' => 'Planning'], "/calendar/events/{$event}")
            ->assertJsonPath('title', 'Planning');

        $attendees = "/calendar/events/{$event}/attendees";
        $attendee = $this->contract('POST', '/calendar/events/{event}/attendees', 201, ['user_id' => $user->id], $attendees)
            ->assertJsonPath('status', 'pending')->json('id');
        $this->contract('GET', '/calendar/events/{event}/attendees', 200, actual: $attendees)
            ->assertJsonPath('data.0.id', $attendee);
        $other = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $other->id, 'role' => 'member']);
        $this->contract('POST', '/calendar/events/{event}/attendees', 201, ['user_id' => $other->id], $attendees);
        $this->assertCursor('/calendar/events/{event}/attendees', $attendees);
        $attendeePath = '/calendar/events/{event}/attendees/{attendee}';
        $this->contract('PATCH', $attendeePath, 200, ['status' => 'accepted'], "{$attendees}/{$attendee}")
            ->assertJsonPath('status', 'accepted');
        $this->contract('POST', '/calendar/events/{event}/attendees', 200, ['user_id' => $user->id], $attendees)
            ->assertJsonPath('status', 'accepted')->assertJsonPath('id', $attendee);
        $this->contract('GET', $attendeePath, 200, actual: "{$attendees}/{$attendee}");
        $this->contract('DELETE', $attendeePath, 204, actual: "{$attendees}/{$attendee}");

        $feed = $this->contract('POST', '/calendar/feeds', 201, ['name' => 'My Calendar'])->json();
        $this->contract('POST', '/calendar/feeds', 201, ['name' => 'Other']);
        $this->assertCursor('/calendar/feeds', '/calendar/feeds');
        $feedPath = '/calendar/feeds/'.$feed['id'];
        $this->contract('GET', '/calendar/feeds/{feed}', 200, actual: $feedPath);
        $this->contract('PATCH', '/calendar/feeds/{feed}', 200, ['name' => 'Renamed'], $feedPath)
            ->assertJsonPath('name', 'Renamed');
        $this->get($feed['url'])->assertOk();
        $this->contract('DELETE', '/calendar/feeds/{feed}', 204, actual: $feedPath);
        $this->get($feed['url'])->assertNotFound();
        $this->contract('DELETE', '/calendar/events/{event}', 204, actual: "/calendar/events/{$event}");
    }

    public function test_new_calendar_event_is_visible_to_its_creator_in_the_window_and_ics_export(): void
    {
        $creator = $this->actAsOwner();
        $id = $this->contract('POST', '/calendar/events', 201, [
            'title' => 'API planning', 'start_at' => '2026-05-19T09:00:00Z', 'end_at' => '2026-05-19T10:00:00Z',
            'all_day' => false, 'location' => 'Remote',
        ])->assertJsonPath('title', 'API planning')->assertJsonPath('all_day', false)
            ->assertJsonPath('creator_id', $creator->id)->json('id');
        $query = '?starts_at=2026-05-19T00:00:00Z&ends_at=2026-05-20T00:00:00Z';
        $this->contract('GET', '/calendar/events', 200, actual: '/calendar/events'.$query)->assertJsonPath('data.0.id', $id);
        $this->contract('GET', '/calendar/events/{event}', 200, actual: "/calendar/events/{$id}")
            ->assertJsonPath('title', 'API planning')->assertJsonPath('creator_id', $creator->id);
        $this->contract('GET', '/calendar/export', 200, actual: '/calendar/export'.$query)
            ->assertHeader('Content-Type', 'text/calendar; charset=utf-8')->assertSee('SUMMARY:API planning', false);
    }

    public function test_ics_transfer_and_input_errors(): void
    {
        $this->actAsOwner();
        $ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Imported event\r\nDTSTART:20261202T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        $this->assertOpenApi(
            $this->post($this->url('/calendar/import-file'), ['file' => UploadedFile::fake()->createWithContent('events.ics', $ics)], ['Idempotency-Key' => (string) Str::uuid()]),
            'POST', self::PREFIX.'/calendar/import-file', 200,
        )->assertJsonPath('imported_count', 1);
        $this->contract('POST', '/calendar/import-url', 422, ['url' => 'http://127.0.0.1/calendar.ics'])->assertJsonValidationErrors('url');
        $this->mock(FetchCalendarIcs::class)->shouldReceive('fetch')->with('https://example.test/events.ics')->once()->andReturn($ics);
        $this->contract('POST', '/calendar/import-url', 200, ['url' => 'https://example.test/events.ics'])->assertJsonPath('imported_count', 1);
        $this->assertStringContainsString('SUMMARY:Imported event', $this->contract('GET', '/calendar/export', 200)->getContent());

        foreach ([
            ['/files', 'file'],
            ['/folders', 'name'],
            ['/storage-disks', 'driver'],
            ['/calendar/events', 'start_at'],
            ['/calendar/import-file', 'file'],
            ['/calendar/import-url', 'url'],
        ] as [$path, $field]) {
            $this->contract('POST', $path, 422)->assertJsonValidationErrors($field);
        }
        $this->contract('GET', '/files', 422, actual: '/files?cursor=junk')->assertJsonValidationErrors('cursor');
        $this->contract('GET', '/calendar/events', 422, actual: '/calendar/events?starts_at=not-a-date')->assertJsonValidationErrors('starts_at');
    }

    public function test_foreign_object_ids_do_not_cross_the_path_workspace_boundary(): void
    {
        $user = $this->actAsOwner();
        $second = Workspace::create(['name' => 'Second workspace', 'slug' => 'second-files-calendar', 'owner_id' => $user->id]);
        WorkspaceMember::create(['workspace_id' => $second->id, 'user_id' => $user->id, 'role' => 'owner']);
        $foreignFolder = $this->contract('POST', '/folders', 201, ['name' => 'Foreign folder'], workspace: $second)->json('id');
        $foreignEvent = $this->contract('POST', '/calendar/events', 201, [
            'title' => 'Foreign event', 'start_at' => '2026-12-02T10:00:00Z',
        ], workspace: $second)->json('id');
        $foreignDisk = $this->contract('GET', '/storage-disks', 200, workspace: $second)->json('data.0.id');
        $foreignFeed = $this->contract('POST', '/calendar/feeds', 201, ['name' => 'Foreign feed'], workspace: $second)->json('id');

        $this->contract('GET', '/files/{file}', 404, actual: "/files/{$foreignFolder}");
        $this->contract('GET', '/files', 404, actual: "/files?folder_id={$foreignFolder}");
        $this->contract('POST', '/folders', 404, ['name' => 'Hidden', 'disk_id' => $foreignDisk]);
        $this->contract('GET', '/storage-disks/{disk}', 404, actual: "/storage-disks/{$foreignDisk}");
        $this->contract('GET', '/calendar/events/{event}', 404, actual: "/calendar/events/{$foreignEvent}");
        $this->contract('GET', '/calendar/events/{event}/attendees', 404, actual: "/calendar/events/{$foreignEvent}/attendees");
        $this->contract('GET', '/calendar/feeds/{feed}', 404, actual: "/calendar/feeds/{$foreignFeed}");
    }

    private function actAsOwner(): User
    {
        $owner = User::factory()->create();
        WorkspaceMember::updateOrCreate(['workspace_id' => $this->workspace->id, 'user_id' => $owner->id], ['role' => 'admin']);
        $this->actingAs($owner, 'web');

        return $owner;
    }

    private function url(string $suffix, ?Workspace $workspace = null): string
    {
        return '/api/v1/workspaces/'.($workspace ?? $this->workspace)->id.$suffix;
    }

    private function contract(string $method, string $path, int $status, array $data = [], ?string $actual = null, ?Workspace $workspace = null): TestResponse
    {
        return $this->assertOpenApi(
            $this->json(
                $method,
                $this->url($actual ?? $path, $workspace),
                $data,
                str_ends_with($path, '/purge') || $method === 'POST' && in_array($path, ['/calendar/import-url', '/calendar/import-file', '/calendar/feeds', '/calendar/events', '/files/{file}/copy', '/folders', '/files', '/storage-disks'], true) ? ['Idempotency-Key' => (string) Str::uuid()] : [],
            ),
            $method, self::PREFIX.$path, $status,
        );
    }

    private function assertCursor(string $path, string $actual): void
    {
        $url = $actual.(str_contains($actual, '?') ? '&' : '?').'limit=1';
        $first = $this->contract('GET', $path, 200, actual: $url)->assertJsonPath('meta.has_more', true);
        $next = $first->json('meta.next_cursor');
        $second = $this->contract('GET', $path, 200, actual: $url.'&cursor='.$next);
        $this->assertNotSame($first->json('data.0'), $second->json('data.0'));
        $this->contract('GET', $path, 200, actual: $url.'&cursor='.$second->json('meta.prev_cursor'))
            ->assertExactJson($first->json());
    }
}
