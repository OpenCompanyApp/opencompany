<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Chat\Application\Messages;
use App\Events\ChatMessageChanged;
use App\Events\ChatTypingChanged;
use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\Message;
use App\Models\MessageAttachment;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Database\Events\QueryExecuted;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the chat contract through tenant routes, including staged-file ownership. */
class ChatContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const WORKSPACE = '/workspaces/{workspace}';

    private const CHANNEL = '/channels/{channel}';

    private const MESSAGE = self::CHANNEL.'/messages/{message}';

    protected function setUp(): void
    {
        parent::setUp();

        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
    }

    public function test_private_channels_do_not_become_visible_to_workspace_admins(): void
    {
        $actor = User::factory()->create();
        $reader = User::factory()->create();
        $hiddenFrom = User::factory()->create();
        $this->role($reader, 'member');
        $this->role($hiddenFrom, 'admin');
        $this->chat('GET', '/channels', '/channels', 401);
        $this->actingAs($actor);
        $this->chat('POST', '/channels', '/channels', 422, ['type' => 'dm'])
            ->assertJsonValidationErrors(['type', 'name']);

        $channel = $this->chat('POST', '/channels', '/channels', 201, [
            'name' => 'Planning',
            'type' => 'private',
            'member_ids' => [$reader->id],
        ])->assertJsonCount(2, 'members')->json('id');
        $this->actingAs($reader);
        $this->chat('GET', "/channels/{$channel}", self::CHANNEL, 200)->assertJsonPath('name', 'Planning');

        $this->actingAs($hiddenFrom);
        $this->chat('GET', '/channels?type=private', '/channels', 200)->assertJsonCount(0, 'data');
        $this->chat('GET', "/channels/{$channel}", self::CHANNEL, 404)->assertJsonPath('code', 'not_found');
        $this->chat('POST', "/channels/{$channel}/messages", self::CHANNEL.'/messages', 404, ['content' => 'Invisible channel.']);
        $this->chat('PUT', "/channels/{$channel}/members/{$hiddenFrom->id}", self::CHANNEL.'/members/{participant}', 404);
    }

    public function test_workspace_and_participant_lookups_are_scoped_before_membership_changes(): void
    {
        $actor = User::factory()->create();
        $member = User::factory()->create();
        $this->role($member, 'member');
        $outsideWorkspace = Workspace::create(['name' => 'Other', 'slug' => 'other']);
        $outsider = User::factory()->create(['workspace_id' => $outsideWorkspace->id]);
        WorkspaceMember::query()->where('user_id', $outsider->id)->where('workspace_id', $this->workspace->id)->delete();
        $this->actingAs($actor);

        $this->assertOpenApi(
            $this->getJson("/api/v1/workspaces/{$outsideWorkspace->id}/channels"),
            'GET', self::WORKSPACE.'/channels', 404,
        );
        $this->chat('GET', '/chat-participants?limit=1', '/chat-participants', 200)->assertJsonCount(1, 'data');
        $this->chat('GET', '/chat-participants?type=robot', '/chat-participants', 422);
        $this->chat('POST', '/channels', '/channels', 404, ['name' => 'Planning', 'member_ids' => [$outsider->id]]);
        $channel = $this->chat('POST', '/channels', '/channels', 201, ['name' => 'Planning'])->json('id');
        $path = "/channels/{$channel}/members";
        $members = self::CHANNEL.'/members/{participant}';

        $this->chat('PUT', "{$path}/{$outsider->id}", $members, 404);
        $this->chat('PUT', "{$path}/{$member->id}", $members, 200)->assertJsonPath('user_id', $member->id);
        $this->chat('PUT', "/channels/{$channel}/read", self::CHANNEL.'/read', 204);
        $this->chat('DELETE', "{$path}/{$member->id}", $members, 204);
        $this->role($member, 'viewer');
        $this->actingAs($member);
        $this->chat('GET', "/channels/{$channel}", self::CHANNEL, 200);
        $this->chat('POST', "/channels/{$channel}/messages", self::CHANNEL.'/messages', 403, ['content' => 'No write.']);
        $this->chat('PUT', "{$path}/{$member->id}", $members, 403);
    }

    public function test_viewer_can_mark_their_direct_message_read_without_disclosing_hidden_channels(): void
    {
        $viewer = User::factory()->create();
        $peer = User::factory()->create();
        $this->role($viewer, 'viewer');
        $this->actingAs($viewer);
        $hidden = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'private']);
        $this->chat('PUT', "/channels/{$hidden->id}/read", self::CHANNEL.'/read', 404)->assertJsonPath('code', 'not_found');

        // Direct conversations share the channel read operation and membership marker.
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'dm']);
        $own = $channel->members()->create(['user_id' => $viewer->id, 'role' => 'member']);
        $other = $channel->members()->create(['user_id' => $peer->id, 'role' => 'member']);
        $this->chat('PUT', "/channels/{$channel->id}/read", self::CHANNEL.'/read', 204);
        $this->assertNotNull($own->fresh()->last_read_at);
        $this->assertNull($other->fresh()->last_read_at);
    }

    public function test_viewer_typing_is_transient_and_uses_the_authenticated_participant(): void
    {
        Event::fake([ChatTypingChanged::class]);
        $actor = User::factory()->create();
        $this->role($actor, 'viewer');
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $hidden = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'private']);
        $this->actingAs($actor);
        $url = "/channels/{$channel->id}/typing";
        $spec = self::CHANNEL.'/typing';

        $this->chat('PUT', "/channels/{$hidden->id}/typing", $spec, 404, ['is_typing' => true])->assertJsonPath('code', 'not_found');
        $this->chat('PUT', $url, $spec, 422, ['is_typing' => 'true'])->assertJsonValidationErrors(['is_typing']);
        $this->chat('PUT', $url, $spec, 204, ['is_typing' => true, 'user_id' => 'forged']);
        Event::assertDispatched(ChatTypingChanged::class, fn (ChatTypingChanged $event) => $event->broadcastWith() === [
            'channel_id' => $channel->id, 'user_id' => $actor->id, 'is_typing' => true,
        ]);
        Event::assertDispatchedTimes(ChatTypingChanged::class, 1);
    }

    public function test_direct_message_open_is_idempotent_and_private_to_the_pair(): void
    {
        $one = User::factory()->create();
        $two = User::factory()->create();
        $admin = User::factory()->create();
        $this->role($two, 'member');
        $this->role($admin, 'admin');
        $this->actingAs($one);
        $spec = '/direct-messages/{participant}';

        $this->chat('PUT', "/direct-messages/{$one->id}", $spec, 422)->assertJsonValidationErrors(['participant']);
        $this->chat('PUT', '/direct-messages/missing', $spec, 404);
        $first = $this->chat('PUT', "/direct-messages/{$two->id}", $spec, 200)
            ->assertJsonPath('type', 'dm')->assertJsonCount(2, 'members')->json('id');

        $this->actingAs($two);
        $this->chat('PUT', "/direct-messages/{$one->id}", $spec, 200)->assertJsonPath('id', $first);
        $this->actingAs($admin);
        $this->chat('GET', "/channels/{$first}", self::CHANNEL, 404);
    }

    public function test_history_cursors_and_reply_anchors_are_stable_across_timestamp_ties(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $url = "/channels/{$channel->id}/messages";
        $spec = self::CHANNEL.'/messages';
        $this->travelTo(now()->startOfSecond());
        $original = $this->chat('POST', $url, $spec, 201, ['content' => 'Original.'])->json('id');
        $reply = $this->chat('POST', $url, $spec, 201, ['content' => 'Reply.', 'reply_to_id' => $original])->json('id');
        // Older messages use the non-null stored timestamp for both display and ordering.
        \App\Models\Message::query()->whereKey($original)->update(['created_at' => null]);
        $items = [$original, $reply];
        rsort($items, SORT_STRING);

        $first = $this->chat('GET', $url.'?limit=1', $spec, 200)
            ->assertJsonPath('data.0.id', $items[0]);
        $cursor = $first->json('meta.next_cursor');
        $second = $this->chat('GET', $url.'?limit=1&cursor='.$cursor, $spec, 200)
            ->assertJsonPath('data.0.id', $items[1])->assertJsonPath('meta.has_more', false);
        $this->chat('GET', $url.'?limit=1&cursor='.$second->json('meta.prev_cursor'), $spec, 200)
            ->assertExactJson($first->json());
        $this->chat('GET', $url.'?before='.$items[0], $spec, 200)->assertJsonPath('data.0.id', $items[1]);
        $this->chat('GET', $url.'?after='.$items[1], $spec, 200)->assertJsonPath('data.0.id', $items[0]);
        $this->chat('GET', $url.'?reply_to_id='.$original, $spec, 200)->assertJsonPath('data.0.id', $reply);
        $this->chat('GET', $url.'?before='.$original.'&after='.$reply, $spec, 422)->assertJsonValidationErrors(['before']);
        $this->chat('GET', $url.'?cursor=malformed', $spec, 422)->assertJsonValidationErrors(['cursor']);
        $this->chat('POST', $url, $spec, 422, ['content' => ''])->assertJsonValidationErrors(['content']);
        $this->chat('POST', $url, $spec, 404, ['content' => 'Bad reply.', 'reply_to_id' => 'missing']);
    }

    public function test_reactions_pins_and_deletes_use_the_message_parent_and_existing_policies(): void
    {
        $author = User::factory()->create();
        $member = User::factory()->create();
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $message = Message::factory()->create(['author_id' => $author->id, 'channel_id' => $channel->id]);
        $url = "/channels/{$channel->id}/messages/{$message->id}";

        $this->actingAs($author);
        $this->chat('GET', $url, self::MESSAGE, 200)->assertJsonPath('id', $message->id);
        $this->chat('POST', $url.'/reactions', self::MESSAGE.'/reactions', 422)->assertJsonValidationErrors(['emoji']);
        $reaction = $this->chat('POST', $url.'/reactions', self::MESSAGE.'/reactions', 201, ['emoji' => '👍'])->json('id');
        $this->chat('POST', $url.'/reactions', self::MESSAGE.'/reactions', 200, ['emoji' => '👍'])->assertJsonPath('id', $reaction);
        $this->chat('PUT', $url.'/pin', self::MESSAGE.'/pin', 200)->assertJsonPath('reactions.0.id', $reaction);
        $this->chat('GET', "/channels/{$channel->id}/messages?pinned=true", self::CHANNEL.'/messages', 200)->assertJsonCount(1, 'data');
        $this->chat('DELETE', $url.'/pin', self::MESSAGE.'/pin', 204);

        $this->role($member, 'member');
        $this->actingAs($member);
        $this->chat('DELETE', $url.'/reactions/'.$reaction, self::MESSAGE.'/reactions/{reaction}', 403);
        $this->chat('DELETE', $url, self::MESSAGE, 403);

        $this->actingAs($author);
        $this->chat('DELETE', $url.'/reactions/'.$reaction, self::MESSAGE.'/reactions/{reaction}', 204);
        $this->chat('DELETE', $url, self::MESSAGE, 204);
        $this->chat('GET', $url, self::MESSAGE, 404);
        $this->chat('POST', "/channels/{$channel->id}/compact", self::CHANNEL.'/compact', 422);
    }

    public function test_overlapping_reaction_adds_return_the_single_winner_and_broadcast_once(): void
    {
        $actor = User::factory()->create();
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $message = Message::factory()->create(['author_id' => $actor->id, 'channel_id' => $channel->id]);
        $url = "/channels/{$channel->id}/messages/{$message->id}/reactions";
        $path = self::MESSAGE.'/reactions';
        $emoji = '👍';
        $body = ['emoji' => $emoji];
        $this->actingAs($actor);
        Event::fake([ChatMessageChanged::class]);

        // Interleave two ensures after the first has missed the lookup and
        // before it inserts. The first request must recover from the unique
        // constraint inside its savepoint and return the winning row.
        $competing = false;
        $winner = null;
        DB::listen(function (QueryExecuted $query) use ($actor, $message, $emoji, &$competing, &$winner): void {
            if (! $competing && str_starts_with($query->sql, 'select') && str_contains($query->sql, '"message_reactions"')) {
                $competing = true;
                $winner = app(Messages::class)->addReaction($actor, $message, $emoji);
            }
        });
        $replay = $this->chat('POST', $url, $path, 200, $body);
        $this->assertNotNull($winner);
        $this->assertTrue($winner->wasRecentlyCreated);
        $replay->assertJsonPath('id', $winner->id);
        $this->assertSame(1, $message->reactions()->count());
        Event::assertDispatchedTimes(ChatMessageChanged::class, 1);

        $foreign = Workspace::create(['name' => 'Foreign Chat', 'slug' => 'foreign-chat']);
        $foreignChannel = Channel::factory()->create(['workspace_id' => $foreign->id]);
        $foreignMessage = Message::factory()->create(['channel_id' => $foreignChannel->id]);
        $this->chat('POST', "/channels/{$channel->id}/messages/{$foreignMessage->id}/reactions", $path, 404, $body);
        $this->role($actor, 'viewer');
        $this->chat('POST', $url, $path, 403, $body)->assertJsonPath('code', 'role_read_only');
        Event::assertDispatchedTimes(ChatMessageChanged::class, 1);
    }

    public function test_reaction_receipts_replay_creation_and_existing_responses_after_authorization(): void
    {
        $actor = User::factory()->create();
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $message = Message::factory()->create(['author_id' => $actor->id, 'channel_id' => $channel->id]);
        $url = '/api/v1/workspaces/'.$this->workspace->id."/channels/{$channel->id}/messages/{$message->id}/reactions";
        $path = self::WORKSPACE.self::MESSAGE.'/reactions';
        $body = ['emoji' => '👍'];
        $creation = ['Idempotency-Key' => 'create-reaction'];
        $existing = ['Idempotency-Key' => 'ensure-existing-reaction'];
        $this->actingAs($actor);
        Event::fake([ChatMessageChanged::class]);

        $created = $this->assertOpenApi($this->postJson($url, $body, $creation), 'POST', $path, 201);
        $this->assertOpenApi($this->postJson($url, $body, $creation), 'POST', $path, 201)
            ->assertExactJson($created->json());
        $this->assertOpenApi($this->postJson($url, $body, $existing), 'POST', $path, 200)
            ->assertExactJson($created->json());
        $this->assertOpenApi($this->postJson($url, $body, $existing), 'POST', $path, 200)
            ->assertExactJson($created->json());
        $this->assertOpenApi($this->postJson($url, ['emoji' => '🎉'], $creation), 'POST', $path, 409);

        // A receipt cannot bypass the current write policy.
        $this->role($actor, 'viewer');
        $this->assertOpenApi($this->postJson($url, $body, $creation), 'POST', $path, 403);
        $this->assertSame(1, $message->reactions()->count());
        Event::assertDispatchedTimes(ChatMessageChanged::class, 1);
    }

    public function test_runtime_tasks_approvals_and_status_stay_within_the_readable_channel(): void
    {
        $actor = User::factory()->create();
        $reader = User::factory()->create();
        $agent = User::factory()->agent()->create();
        $this->actingAs($actor);
        $channel = $this->chat('POST', '/channels', '/channels', 201, ['name' => 'Private', 'type' => 'private'])->json('id');
        $parent = "/channels/{$channel}";
        $message = Message::factory()->create(['author_id' => $actor->id, 'channel_id' => $channel]);
        $task = Task::createPending($message, $agent, $channel);
        $task->update(['result' => ['prompt_tokens' => 42, 'error' => 'Provider returned password=fixture-error-value']]);
        $step = $task->addStep('Remote error password=fixture-step-error', 'action', [
            'arguments' => ['headers' => ['Authorization' => 'fixture-header-value'], 'limit' => 5],
            'result' => [['apiKey' => 'fixture-key-value', 'id' => 'record-1']],
            'code_meta' => ['error' => ['message' => 'Rejected token=fixture-code-value']],
            'durationMs' => 10,
        ]);
        $approval = ApprovalRequest::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => $this->workspace->id,
            'channel_id' => $channel,
            'requester_id' => $agent->id,
            'type' => 'action',
            'title' => 'Review the next step',
            'description' => 'An agent is waiting for a decision.',
            'status' => 'pending',
        ]);

        $chat = $this->chat('GET', $parent.'/response-tasks', self::CHANNEL.'/response-tasks', 200)
            ->assertJsonPath('data.0.id', $task->id)->assertJsonCount(1, 'data.0.steps')
            ->assertJsonPath('data.0.result.prompt_tokens', 42)
            ->assertJsonPath('data.0.result.error', 'Provider returned password=[redacted]')
            ->assertJsonPath('data.0.steps.0.description', 'Remote error password=[redacted]')
            ->assertJsonPath('data.0.steps.0.metadata.arguments.headers.Authorization', '[redacted]')
            ->assertJsonPath('data.0.steps.0.metadata.arguments.limit', 5)
            ->assertJsonPath('data.0.steps.0.metadata.result.0.apiKey', '[redacted]')
            ->assertJsonPath('data.0.steps.0.metadata.result.0.id', 'record-1')
            ->assertJsonPath('data.0.steps.0.metadata.code_meta.error.message', 'Rejected token=[redacted]')
            ->assertJsonPath('data.0.steps.0.metadata.duration_ms', 10);

        $work = $this->assertOpenApi(
            $this->getJson('/api/v1/workspaces/'.$this->workspace->id.'/tasks/'.$task->id),
            'GET', self::WORKSPACE.'/tasks/{task}', 200,
        );
        foreach (['fixture-error-value', 'fixture-step-error', 'fixture-header-value', 'fixture-key-value', 'fixture-code-value'] as $secret) {
            $chat->assertDontSee($secret);
            $work->assertDontSee($secret);
        }
        $work->assertJsonPath('steps.0.metadata.arguments.limit', 5)->assertJsonPath('result.prompt_tokens', 42);
        $this->assertSame('fixture-header-value', $step->fresh()->metadata['arguments']['headers']['Authorization']);
        $this->chat('GET', $parent.'/approval-cards', self::CHANNEL.'/approval-cards', 200)
            ->assertJsonPath('data.0.id', $approval->id);
        $this->chat('GET', '/chat-status?channel_id='.$channel, '/chat-status', 200)
            ->assertJsonPath('conversation.last_run.id', $task->id);

        $this->actingAs($reader);
        $this->chat('GET', $parent.'/response-tasks', self::CHANNEL.'/response-tasks', 404);
        $this->chat('GET', $parent.'/approval-cards', self::CHANNEL.'/approval-cards', 404);
        $this->chat('GET', '/chat-status?channel_id='.$channel, '/chat-status', 404);
        $this->chat('GET', '/chat-status', '/chat-status', 200)->assertJsonPath('messages_total', 0);

        $cancel = $parent.'/response-tasks/'.$task->id.'/cancel';
        $cancelPath = self::CHANNEL.'/response-tasks/{task}/cancel';
        $this->chat('POST', $cancel, $cancelPath, 404);

        $this->actingAs($actor);
        $foreign = Workspace::create(['name' => 'Foreign Runtime', 'slug' => 'foreign-runtime']);
        $foreignChannel = Channel::factory()->create(['workspace_id' => $foreign->id]);
        $foreignAgent = User::factory()->agent()->create(['workspace_id' => $foreign->id]);
        $foreignMessage = Message::factory()->create(['channel_id' => $foreignChannel->id]);
        $foreignTask = Task::createPending($foreignMessage, $foreignAgent, $foreignChannel->id);

        // A bad UUID, an absent UUID and a foreign UUID have one concealed
        // response. The bad UUID would previously fail the PostgreSQL query.
        foreach (['not-a-uuid', (string) Str::uuid(), $foreignTask->id] as $unavailableId) {
            $this->chat('POST', "{$parent}/response-tasks/{$unavailableId}/cancel", $cancelPath, 404)
                ->assertJsonPath('code', 'not_found');
        }
        $this->assertSame(Task::STATUS_PENDING, $foreignTask->fresh()->status);
        $this->chat('POST', $cancel, $cancelPath, 204);
        $this->chat('POST', $cancel, $cancelPath, 204);
        $this->assertSame(Task::STATUS_CANCELLED, $task->fresh()->status);
    }

    public function test_upload_replay_fingerprints_the_bytes_and_rechecks_channel_access(): void
    {
        Storage::fake('local');
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'private']);
        $channel->members()->create(['user_id' => $actor->id, 'role' => 'member']);
        $url = '/api/v1/workspaces/'.$this->workspace->id.'/channels/'.$channel->id.'/attachments';
        $upload = fn (string $contents) => $this->post($url, [
            'file' => UploadedFile::fake()->createWithContent('same.txt', $contents),
        ], ['Idempotency-Key' => 'upload-notes', 'Accept' => 'application/json']);

        $first = $upload('first')->assertCreated();
        $upload('first')->assertCreated()->assertExactJson($first->json());
        $upload('other')->assertConflict()->assertJsonPath('code', 'conflict');
        $channel->members()->where('user_id', $actor->id)->delete();
        $upload('first')->assertNotFound();
    }

    public function test_staged_upload_claim_is_atomic_and_downloads_are_scoped(): void
    {
        Storage::fake('attachments');
        Storage::fake('public');
        $uploader = User::factory()->create();
        $reader = User::factory()->create();
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $this->actingAs($uploader);
        $parent = "/channels/{$channel->id}";
        $url = '/api/v1/workspaces/'.$this->workspace->id.$parent.'/attachments';
        $spec = self::CHANNEL.'/attachments';
        $this->chat('POST', $parent.'/attachments', $spec, 422)->assertJsonValidationErrors(['file']);

        $staged = $this->assertOpenApi($this->post($url, [
            'file' => UploadedFile::fake()->createWithContent('notes.txt', 'Planning notes'),
        ], ['Idempotency-Key' => (string) Str::uuid()]), 'POST', self::WORKSPACE.$spec, 201);
        $staged->assertJsonPath('size_bytes', strlen('Planning notes'));
        $id = $staged->json('id');
        $download = $staged->json('download_url');
        $key = MessageAttachment::findOrFail($id)->url;
        Storage::disk('attachments')->assertExists($key);
        Storage::disk('public')->assertMissing($key);

        $this->actingAs($reader);
        $this->getJson($download)->assertNotFound();
        $this->chat('POST', $parent.'/messages', self::CHANNEL.'/messages', 404, ['content' => '', 'attachment_ids' => [$id]]);
        $this->actingAs($uploader);
        $this->chat('POST', $parent.'/messages', self::CHANNEL.'/messages', 404, ['content' => '', 'attachment_ids' => [$id, 'missing']]);
        $this->chat('POST', $parent.'/messages', self::CHANNEL.'/messages', 201, ['content' => null, 'attachment_ids' => [$id]])
            ->assertJsonPath('attachments.0.id', $id);
        $this->chat('POST', $parent.'/messages', self::CHANNEL.'/messages', 404, ['content' => '', 'attachment_ids' => [$id]]);
        $this->assertDatabaseCount('messages', 1);

        $this->actingAs($reader);
        $this->role($reader, 'viewer');
        $this->assertOpenApi($this->get($download), 'GET', self::WORKSPACE.$spec.'/{attachment}', 200)
            ->assertDownload('notes.txt')
            ->assertStreamedContent('Planning notes');
        $signed = $this->chat('POST', $parent.'/attachments/'.$id.'/download-url', $spec.'/{attachment}/download-url', 200)
            ->assertHeader('Cache-Control', 'no-store, private')->json('url');
        $this->assertNotNull(parse_url($signed, PHP_URL_HOST));
        Auth::guard('web')->logout();
        Auth::forgetGuards();
        $this->get($download)->assertUnauthorized();
        $this->get($signed)->assertDownload('notes.txt');
        $this->get($signed.'&extra=1')->assertForbidden();
        $this->travel(6)->minutes();
        $this->get($signed)->assertForbidden();
        $this->travelBack();
        $this->workspace->members()->detach($reader->id);
        $this->get($signed)->assertNotFound();
    }

    public function test_download_and_signed_redemption_follow_current_channel_permissions(): void
    {
        Storage::fake('attachments');
        Storage::fake('public');
        $owner = User::factory()->create();
        $this->actingAs($owner);
        $channel = $this->chat('POST', '/channels', '/channels', 201, ['name' => 'Private', 'type' => 'private'])->json('id');
        $parent = "/channels/{$channel}";
        $file = $this->post('/api/v1/workspaces/'.$this->workspace->id.$parent.'/attachments', [
            'file' => UploadedFile::fake()->createWithContent('legacy.txt', 'Private attachment'),
        ], ['Idempotency-Key' => (string) Str::uuid()])->assertCreated();
        $id = $file->json('id');
        $download = $file->json('download_url');
        $key = MessageAttachment::findOrFail($id)->url;
        Storage::disk('attachments')->assertExists($key);
        Storage::disk('public')->assertMissing($key);
        $this->get($download)->assertStreamedContent('Private attachment');
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign-attachment']);
        WorkspaceMember::create(['workspace_id' => $foreign->id, 'user_id' => $owner->id, 'role' => 'owner']);
        $this->get(str_replace($this->workspace->id, $foreign->id, $download))->assertNotFound();
        $grant = $this->chat('POST', $parent.'/attachments/'.$id.'/download-url', self::CHANNEL.'/attachments/{attachment}/download-url', 200)->json('url');

        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $owner->id)->delete();
        $this->get($download)->assertNotFound();
        $this->get($grant)->assertNotFound();
    }

    private function role(User $user, string $role): void
    {
        WorkspaceMember::updateOrCreate([
            'workspace_id' => $this->workspace->id, 'user_id' => $user->id,
        ], ['role' => $role]);
    }

    /** @param array<string, mixed> $body */
    private function chat(string $method, string $uri, string $path, int $status, array $body = []): TestResponse
    {
        return $this->assertOpenApi(
            $this->json($method, '/api/v1/workspaces/'.$this->workspace->id.$uri, $body, $method === 'POST' && in_array($path, ['/channels/{channel}/compact', '/channels/{channel}/attachments', '/channels/{channel}/messages', '/channels'], true) ? ['Idempotency-Key' => (string) Str::uuid()] : []),
            $method, self::WORKSPACE.$path, $status,
        );
    }
}
