<?php

namespace Tests\Feature\Api\V1;

use App\Events\NotificationCreated;
use App\Jobs\RecoverTelegramOperation;
use App\Jobs\RunRoutineJob;
use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\Document;
use App\Models\IntegrationSetting;
use App\Models\Notification;
use App\Models\Routine;
use App\Models\Task;
use App\Models\TelegramDelivery;
use App\Models\User;
use App\Models\UserExternalIdentity;
use App\Models\Workspace;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Queue;
use Illuminate\Support\Str;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Verifies the account-area HTTP and recipient-isolation contracts. */
class AccountAreaContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const WORKSPACE = '/workspaces/{workspace}';

    private const TELEGRAM = '/telegram/mini-app/workspaces';

    public function test_inbox_is_paginated_and_only_changes_the_callers_workspace_rows(): void
    {
        $path = self::WORKSPACE.'/notifications';
        $url = '/api/v1/workspaces/'.$this->workspace->id.'/notifications';
        $user = User::factory()->create();
        $other = User::factory()->create();
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $this->workspace->members()->syncWithoutDetaching([$user->id => ['id' => (string) Str::uuid(), 'role' => 'member']]);
        $own = Notification::factory()->mention()->create(['user_id' => $user->id, 'actor_id' => $other->id]);
        $second = Notification::factory()->mention()->create(['user_id' => $user->id, 'actor_id' => null]);
        $notOwn = Notification::factory()->mention()->create(['user_id' => $other->id]);
        $notHere = Notification::factory()->mention()->create(['user_id' => $user->id, 'workspace_id' => $foreign->id]);

        $this->assertOpenApi($this->getJson($url), 'GET', $path, 401);
        $this->assertOpenApi($this->getJson($url.'/unread-count'), 'GET', $path.'/unread-count', 401);
        $this->assertOpenApi($this->patchJson($url.'/'.$own->id, ['is_read' => true]), 'PATCH', $path.'/{notification}', 401);
        $this->assertOpenApi($this->postJson($url.'/mark-all-read'), 'POST', $path.'/mark-all-read', 401);
        $this->actingAs($user);

        $first = $this->assertOpenApi($this->getJson($url.'?limit=1&unread_only=true'), 'GET', $path, 200);
        $next = $first->json('meta.next_cursor');
        $last = $this->assertOpenApi($this->getJson($url.'?limit=1&unread_only=true&cursor='.$next), 'GET', $path, 200);
        $this->assertEqualsCanonicalizing([$own->id, $second->id], [$first->json('data.0.id'), $last->json('data.0.id')]);
        $this->assertOpenApi($this->getJson($url.'?limit=1&unread_only=true&cursor='.$last->json('meta.prev_cursor')), 'GET', $path, 200)
            ->assertExactJson($first->json());
        $this->assertOpenApi($this->getJson($url.'?cursor=invalid'), 'GET', $path, 422);
        $this->assertOpenApi($this->getJson($url.'/unread-count'), 'GET', $path.'/unread-count', 200)
            ->assertExactJson(['count' => 2]);

        $this->assertOpenApi($this->patchJson($url.'/'.$own->id, ['is_read' => '1']), 'PATCH', $path.'/{notification}', 422);
        foreach ([$notOwn->id, $notHere->id] as $concealed) {
            $this->assertOpenApi($this->patchJson($url.'/'.$concealed, ['is_read' => true]), 'PATCH', $path.'/{notification}', 404);
        }
        $this->assertOpenApi($this->patchJson($url.'/'.$own->id, ['is_read' => true]), 'PATCH', $path.'/{notification}', 200)
            ->assertJsonPath('is_read', true)
            ->assertJsonPath('actor', null);
        $this->assertOpenApi($this->postJson($url.'/mark-all-read'), 'POST', $path.'/mark-all-read', 204);
        $this->assertOpenApi($this->getJson($url.'?unread_only=true'), 'GET', $path, 200)->assertJsonCount(0, 'data');
        $this->assertFalse($notOwn->fresh()->is_read);
        $this->assertFalse($notHere->fresh()->is_read);

        $this->workspace->members()->updateExistingPivot($user->id, ['role' => 'viewer']);
        $this->assertOpenApi($this->postJson($url.'/mark-all-read'), 'POST', $path.'/mark-all-read', 403)
            ->assertJsonPath('code', 'role_read_only');
        $this->assertOpenApi($this->patchJson($url.'/'.$own->id, ['is_read' => false]), 'PATCH', $path.'/{notification}', 403);
        $this->assertOpenApi($this->getJson('/api/v1/workspaces/'.$foreign->id.'/notifications'), 'GET', $path, 404);

        $event = new NotificationCreated($own->fresh());
        $this->assertSame('notification.created', $event->broadcastAs());
        $this->assertSame('private-notifications.'.$user->id, $event->broadcastOn()[0]->name);
        $this->assertSame($own->id, $event->broadcastWith()['notification']['id']);
        $this->assertNull($event->broadcastWith()['notification']['actor']);
    }

    public function test_search_paginates_only_visible_matches_and_treats_wildcards_as_literals(): void
    {
        $path = self::WORKSPACE.'/search';
        $url = '/api/v1/workspaces/'.$this->workspace->id.'/search';
        $user = User::factory()->create();
        $other = User::factory()->create();
        $this->workspace->members()->syncWithoutDetaching([$user->id => ['id' => (string) Str::uuid(), 'role' => 'member']]);
        $first = Document::factory()->create(['id' => 'doc-1', 'title' => 'Port % test', 'author_id' => $user->id]);
        $hidden = Document::factory()->create(['id' => 'doc-2', 'title' => 'Port % hidden', 'author_id' => $other->id]);
        $hidden->permissions()->create(['id' => (string) Str::uuid(), 'user_id' => $other->id, 'role' => 'viewer']);
        $last = Document::factory()->create(['id' => 'doc-3', 'title' => 'Port % result', 'author_id' => $user->id]);
        Document::factory()->create(['id' => 'doc-4', 'title' => 'Port unrelated', 'author_id' => $user->id]);
        Channel::factory()->private()->create(['name' => 'Port % private', 'creator_id' => $other->id]);

        $query = '?type=documents&limit=1&q=%25';
        $this->assertOpenApi($this->getJson($url.$query), 'GET', $path, 401);
        $this->actingAs($user);
        $this->assertOpenApi($this->getJson($url.'?type=unknown'), 'GET', $path, 422)->assertJsonValidationErrors(['type', 'q']);

        $page = $this->assertOpenApi($this->getJson($url.$query), 'GET', $path, 200)->assertJsonPath('data.0.id', $first->id);
        $last = $this->assertOpenApi($this->getJson($url.$query.'&cursor='.$page->json('meta.next_cursor')), 'GET', $path, 200)
            ->assertJsonPath('data.0.id', $last->id)->assertJsonPath('meta.has_more', false);
        $this->assertOpenApi($this->getJson($url.$query.'&cursor='.$last->json('meta.prev_cursor')), 'GET', $path, 200)
            ->assertExactJson($page->json());
        $this->assertOpenApi($this->getJson($url.'?q=port&type=channels'), 'GET', $path, 200)->assertJsonCount(0, 'data');

        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $this->assertOpenApi($this->getJson('/api/v1/workspaces/'.$foreign->id.'/search'.$query), 'GET', $path, 404);
    }

    public function test_telegram_signed_launch_scopes_discovery_panels_and_approval_commands(): void
    {
        $user = User::factory()->create();
        $this->workspace->members()->syncWithoutDetaching([$user->id => ['id' => (string) Str::uuid(), 'role' => 'admin']]);
        $second = Workspace::create(['name' => 'Second', 'slug' => 'second']);
        $second->members()->attach($user->id, ['id' => (string) Str::uuid(), 'role' => 'viewer']);
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        foreach ([$this->workspace, $second, $foreign] as $workspace) {
            IntegrationSetting::create([
                'id' => Str::uuid()->toString(),
                'workspace_id' => $workspace->id,
                'integration_id' => 'telegram',
                'enabled' => true,
                'config' => ['api_key' => 'fixture-bot-key', 'bot_username' => 'fixture_bot'],
            ]);
        }

        $base = self::TELEGRAM;
        $url = '/api/v1'.$base;
        $body = ['init_data' => $this->telegramInitData()];
        $this->withHeader('Origin', 'http://localhost');
        config(['sanctum.stateful' => ['localhost']]);

        $this->assertOpenApi($this->postJson($url, []), 'POST', $base, 422)->assertJsonValidationErrors('init_data');
        $this->assertOpenApi($this->postJson($url, ['init_data' => 'not-signed']), 'POST', $base, 401)->assertJsonPath('code', 'invalid_init_data');
        $this->assertOpenApi($this->postJson($url, $body), 'POST', $base, 403)->assertJsonPath('code', 'telegram_user_not_linked');
        UserExternalIdentity::create(['id' => Str::uuid()->toString(), 'provider' => 'telegram', 'external_id' => '1234', 'user_id' => $user->id]);

        $this->assertOpenApi($this->postJson($url.'?cursor=ignored', $body), 'POST', $base, 200)->assertJsonCount(2, 'data');
        $page = $this->assertOpenApi($this->postJson($url, $body + ['limit' => 1]), 'POST', $base, 200)->assertJsonPath('meta.has_more', true);
        $last = $this->assertOpenApi($this->postJson($url, $body + ['limit' => 1, 'cursor' => $page->json('meta.next_cursor')]), 'POST', $base, 200)
            ->assertJsonPath('meta.has_more', false);
        $this->assertEqualsCanonicalizing([$this->workspace->id, $second->id], [$page->json('data.0.id'), $last->json('data.0.id')]);

        $context = $base.'/{workspace}/context';
        $here = $url.'/'.$this->workspace->id;
        $this->assertOpenApi($this->postJson($here.'/context', $body), 'POST', $context, 200)->assertJsonPath('user.id', $user->id);
        $this->assertOpenApi($this->postJson($url.'/'.$foreign->id.'/context', $body), 'POST', $context, 404)->assertJsonPath('code', 'not_found');
        $this->assertOpenApi($this->postJson($here.'/context', ['init_data' => $body['init_data'].'bad']), 'POST', $context, 401);

        $panel = $base.'/{workspace}/panels/{panel}';
        foreach (['identity', 'settings', 'approvals', 'tasks', 'files', 'docs', 'routine', 'notifications'] as $name) {
            $this->assertOpenApi($this->postJson($here.'/panels/'.$name, $body), 'POST', $panel, 200);
        }
        $this->assertOpenApi($this->postJson($url.'/'.$second->id.'/panels/settings', $body), 'POST', $panel, 403);
        $this->assertOpenApi($this->postJson($here.'/panels/docs', $body + ['target_id' => 'missing']), 'POST', $panel, 404);
        $this->assertOpenApi($this->postJson($here.'/panels/docs', $body + ['target_id' => 123]), 'POST', $panel, 422);

        $approval = ApprovalRequest::create([
            'id' => Str::uuid()->toString(), 'workspace_id' => $this->workspace->id,
            'channel_id' => Channel::factory()->create()->id, 'requester_id' => User::factory()->agent()->create()->id,
            'type' => 'action', 'title' => 'Approve fixture', 'description' => 'Approval fixture for this workspace.', 'status' => 'pending',
        ]);
        for ($i = 0; $i < 11; $i++) {
            $approval->replicate()->forceFill(['id' => (string) Str::uuid()])->save();
        }
        $this->assertOpenApi($this->postJson($here.'/panels/approvals', $body), 'POST', $panel, 200)
            ->assertJsonPath('pending_count', 12)
            ->assertJsonCount(10, 'items')
            ->assertJsonPath('web_url', '/next/w/'.$this->workspace->slug.'/approvals');

        $request = $body + ['command' => 'approve_approval', 'target_id' => $approval->id];
        $command = $base.'/{workspace}/commands';
        $this->assertOpenApi($this->postJson($here.'/panels/approvals', $body + ['target_id' => $approval->id]), 'POST', $panel, 200);
        $this->assertOpenApi($this->postJson($here.'/commands', $body + ['command' => 'approve_approval']), 'POST', $command, 422);
        $this->assertOpenApi($this->postJson($url.'/'.$second->id.'/commands', $request), 'POST', $command, 403)->assertJsonPath('code', 'role_read_only');
        $this->assertOpenApi($this->postJson($here.'/commands', $request), 'POST', $command, 204);
        $this->assertSame('approved', $approval->fresh()->status);
        $this->assertOpenApi($this->postJson($here.'/commands', $request), 'POST', $command, 409);
    }

    public function test_recovery_replays_with_refreshed_signed_credentials(): void
    {
        Queue::fake();
        config(['telegram.mini_app_enabled' => true]);
        $actor = User::factory()->create();
        $this->workspace->members()->attach($actor->id, ['id' => (string) Str::uuid(), 'role' => 'admin']);
        UserExternalIdentity::create([
            'id' => (string) Str::uuid(), 'provider' => 'telegram', 'external_id' => '1234', 'user_id' => $actor->id,
        ]);
        $setting = IntegrationSetting::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id, 'integration_id' => 'telegram',
            'enabled' => true, 'config' => ['api_key' => 'fixture-bot-key'],
        ]);
        $delivery = TelegramDelivery::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id, 'integration_setting_id' => $setting->id,
            'chat_id' => '1234', 'status' => 'failed', 'attempts' => 1,
        ]);
        $url = '/api/v1'.self::TELEGRAM.'/'.$this->workspace->id.'/commands';
        $request = ['command' => 'retry_telegram_delivery', 'target_id' => $delivery->id];
        $headers = ['Idempotency-Key' => 'recover-delivery'];

        $this->postJson($url, $request + ['init_data' => $this->telegramInitData()])->assertUnprocessable();
        $this->postJson($url, $request + ['init_data' => $this->telegramInitData()], $headers)->assertStatus(202);
        $this->travel(2)->seconds();
        $this->postJson($url, $request + ['init_data' => $this->telegramInitData()], $headers)->assertStatus(202);
        Queue::assertPushed(RecoverTelegramOperation::class, 1);

        $this->workspace->members()->detach($actor);
        $this->postJson($url, $request + ['init_data' => $this->telegramInitData()], $headers)->assertNotFound();
    }

    public function test_telegram_panels_and_commands_resolve_exact_workspace_target_ids(): void
    {
        Queue::fake();
        $user = User::factory()->create();
        $foreign = Workspace::create(['name' => 'Foreign Targets', 'slug' => 'foreign-targets']);
        foreach ([$this->workspace, $foreign] as $workspace) {
            $workspace->members()->attach($user->id, ['id' => (string) Str::uuid(), 'role' => 'admin']);
            IntegrationSetting::create([
                'id' => (string) Str::uuid(), 'workspace_id' => $workspace->id,
                'integration_id' => 'telegram', 'enabled' => true,
                'config' => ['api_key' => 'fixture-bot-key', 'bot_username' => 'fixture_bot'],
            ]);
        }
        UserExternalIdentity::create([
            'id' => (string) Str::uuid(), 'provider' => 'telegram', 'external_id' => '1234', 'user_id' => $user->id,
        ]);
        $this->withHeader('Origin', 'http://localhost');
        config(['sanctum.stateful' => ['localhost']]);

        $routineFields = ['workspace_id' => $this->workspace->id, 'cron_expression' => '0 9 * * *', 'timezone' => 'UTC', 'is_active' => true];
        $decoy = Routine::create(['id' => 'routine-decoy', 'name' => 'routine-daily copy'] + $routineFields);
        $routine = Routine::create(['id' => 'routine-daily', 'name' => 'Daily summary'] + $routineFields);
        $outsideRoutine = Routine::create(['id' => 'routine-foreign', 'name' => 'Foreign', 'workspace_id' => $foreign->id] + $routineFields);
        $taskFields = ['workspace_id' => $this->workspace->id, 'requester_id' => $user->id, 'title' => 'Pending action', 'status' => Task::STATUS_PENDING];
        $task = Task::create(['id' => 'a1010101-aaaa-4aaa-8aaa-aaaaaaaaaaaa'] + $taskFields);
        $otherTask = Task::create(['id' => 'a1010101-bbbb-4bbb-8bbb-bbbbbbbbbbbb'] + $taskFields);
        $outsideTask = Task::create(['id' => (string) Str::uuid(), 'workspace_id' => $foreign->id] + $taskFields);
        $document = Document::factory()->create(['id' => 'document-exact', 'author_id' => $user->id]);

        $body = ['init_data' => $this->telegramInitData()];
        $panel = self::TELEGRAM.'/{workspace}/panels/{panel}';
        $command = self::TELEGRAM.'/{workspace}/commands';
        $here = '/api/v1'.self::TELEGRAM.'/'.$this->workspace->id;

        // A shared prefix, a name prefix, a missing ID, or a full ID from
        // another workspace all conceal the target before any mutation.
        foreach ([
            ['routine', 'pause_routine', ['routine', 'Daily', 'absent', $outsideRoutine->id]],
            ['tasks', 'cancel_task', ['a1010101', '%', (string) Str::uuid(), $outsideTask->id]],
        ] as [$panelName, $operation, $unavailableIds]) {
            foreach ($unavailableIds as $id) {
                $target = $body + ['target_id' => $id];
                $this->assertOpenApi($this->postJson($here.'/panels/'.$panelName, $target), 'POST', $panel, 404)
                    ->assertJsonPath('code', 'not_found');
                $this->assertOpenApi($this->postJson($here.'/commands', $target + ['command' => $operation]), 'POST', $command, 404)
                    ->assertJsonPath('code', 'not_found');
            }
        }
        $this->assertTrue($routine->fresh()->is_active);
        $this->assertTrue($outsideRoutine->fresh()->is_active);
        $this->assertSame(Task::STATUS_PENDING, $task->fresh()->status);
        $this->assertSame(Task::STATUS_PENDING, $outsideTask->fresh()->status);

        foreach ([['routine', $routine->id], ['tasks', $task->id], ['docs', $document->id]] as [$panelName, $id]) {
            $this->assertOpenApi($this->postJson($here.'/panels/'.$panelName, $body + ['target_id' => $id]), 'POST', $panel, 200)
                ->assertJsonPath('id', $id);
        }
        $this->assertOpenApi($this->postJson($here.'/panels/docs', $body + ['target_id' => 'document']), 'POST', $panel, 404);
        $run = $body + ['target_id' => $routine->id, 'command' => 'run_routine'];
        $runHeaders = ['Idempotency-Key' => 'run-exact-target'];
        $this->assertOpenApi($this->postJson($here.'/commands', $body + ['target_id' => 'routine', 'command' => 'run_routine'], $runHeaders), 'POST', $command, 404);
        $this->assertOpenApi($this->postJson($here.'/commands', $run, $runHeaders), 'POST', $command, 202);
        $this->assertOpenApi($this->postJson($here.'/commands', $run, $runHeaders), 'POST', $command, 202);
        Queue::assertPushed(RunRoutineJob::class, 1);
        $this->assertOpenApi($this->postJson($here.'/commands', $body + ['target_id' => $routine->id, 'command' => 'pause_routine']), 'POST', $command, 204);
        $this->assertOpenApi($this->postJson($here.'/commands', $body + ['target_id' => $task->id, 'command' => 'cancel_task']), 'POST', $command, 204);
        $this->assertFalse($routine->fresh()->is_active);
        $this->assertTrue($decoy->fresh()->is_active);
        $this->assertSame(Task::STATUS_CANCELLED, $task->fresh()->status);
        $this->assertSame(Task::STATUS_PENDING, $otherTask->fresh()->status);

        $this->workspace->members()->updateExistingPivot($user->id, ['role' => 'viewer']);
        $this->assertOpenApi($this->postJson($here.'/commands', $body + ['target_id' => $routine->id, 'command' => 'resume_routine']), 'POST', $command, 403)
            ->assertJsonPath('code', 'role_read_only');
        $this->assertFalse($routine->fresh()->is_active);
    }

    private function telegramInitData(): string
    {
        $fields = ['auth_date' => now()->timestamp, 'user' => '{"id":1234,"username":"fixture"}'];
        $key = hash_hmac('sha256', 'fixture-bot-key', 'WebAppData', true);
        $fields['hash'] = hash_hmac('sha256', "auth_date={$fields['auth_date']}\nuser={$fields['user']}", $key);

        return http_build_query($fields);
    }
}
