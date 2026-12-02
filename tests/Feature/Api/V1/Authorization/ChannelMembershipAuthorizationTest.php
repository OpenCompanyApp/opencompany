<?php

namespace Tests\Feature\Api\V1\Authorization;

use App\Models\Channel;
use App\Models\DirectMessage;
use App\Models\Message;
use App\Models\MessageReaction;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Queue;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Private conversations and their resources stay invisible outside the channel membership (GIN-1198). */
class ChannelMembershipAuthorizationTest extends TestCase
{
    use RefreshDatabase;

    private string $base;
    private User $author;
    private User $member;
    private User $admin;
    private Channel $private;
    private Channel $public;
    private Message $secret;

    protected function setUp(): void
    {
        parent::setUp();
        Queue::fake();
        $this->base = "/api/v1/workspaces/{$this->workspace->id}";
        $this->author = $this->human('member');
        $this->member = $this->human('member');
        $this->admin = $this->human('admin');
        $this->private = $this->channel('private');
        $this->public = $this->channel('public');
        $this->secret = $this->message($this->private, 'quarterly numbers');
        $this->message($this->public, 'hello all');
    }

    public function test_non_members_cannot_list_read_or_search_private_channels(): void
    {
        $channel = "$this->base/channels/{$this->private->id}";
        $message = "$channel/messages/{$this->secret->id}";
        foreach ([$this->member, $this->admin] as $actor) {
            $this->actingAs($actor)->getJson("$this->base/channels")->assertOk()
                ->assertJsonFragment(['id' => $this->public->id])->assertJsonMissing(['id' => $this->private->id]);
            foreach ([$channel, "$channel/messages", "$channel/messages?pinned=true", $message,
                "$channel/messages?reply_to_id={$this->secret->id}"] as $url) {
                $this->getJson($url)->assertNotFound()->assertJsonPath('code', 'not_found');
            }
            $this->getJson("$this->base/search?q=quarterly&type=messages")->assertOk()->assertJsonCount(0, 'data');
            $this->getJson("$this->base/search?q=hello&type=messages")->assertOk()->assertJsonCount(1, 'data');
        }
    }

    public function test_member_reads_and_posts_in_a_private_channel(): void
    {
        $channel = "$this->base/channels/{$this->private->id}";
        $this->actingAs($this->author)->getJson($channel)->assertOk();
        $this->getJson("$channel/messages")->assertOk()->assertJsonFragment(['content' => 'quarterly numbers']);
        $this->postJson("$channel/messages", ['content' => 'more'], ['Idempotency-Key' => 'private-message'])->assertCreated();
    }

    public function test_non_member_writes_are_refused_before_any_side_effect(): void
    {
        $channel = "$this->base/channels/{$this->private->id}";
        $message = "$channel/messages/{$this->secret->id}";
        $this->actingAs($this->member);
        $before = Message::count();

        foreach ([
            ['POST', "$channel/messages", ['content' => 'concealed']],
            ['POST', "$message/reactions", ['emoji' => '👍']],
            ['PUT', "$message/pin", []],
            ['DELETE', $message, []],
            ['PUT', "$channel/members/{$this->member->id}", []],
            ['PUT', "$channel/read", []],
        ] as [$method, $url, $body]) {
            $this->json($method, $url, $body, ['Idempotency-Key' => (string) Str::uuid()])
                ->assertNotFound()->assertJsonPath('code', 'not_found');
        }

        $this->assertSame($before, Message::count());
        $this->assertFalse($this->secret->fresh()->is_pinned);
        $this->assertDatabaseMissing('message_reactions', ['message_id' => $this->secret->id]);
        $this->assertDatabaseMissing('channel_members', ['channel_id' => $this->private->id, 'user_id' => $this->member->id]);
        Queue::assertNothingPushed();
    }

    public function test_only_message_authors_or_moderators_can_delete_and_only_reaction_owners_can_remove(): void
    {
        $message = $this->message($this->public, 'mine');
        $reaction = MessageReaction::create(['id' => (string) Str::uuid(), 'message_id' => $message->id, 'user_id' => $this->author->id, 'emoji' => '👍']);
        $url = "$this->base/channels/{$this->public->id}/messages/{$message->id}";

        $this->actingAs($this->member)->deleteJson($url)->assertForbidden()->assertJsonPath('code', 'message_owner_required');
        $this->deleteJson("$url/reactions/{$reaction->id}")->assertForbidden()->assertJsonPath('code', 'reaction_owner_required');
        $this->assertNotNull($message->fresh());
        $this->assertNotNull($reaction->fresh());

        $this->actingAs($this->author)->deleteJson("$url/reactions/{$reaction->id}")->assertNoContent();
        $this->assertNull($reaction->fresh());
        $this->actingAs($this->admin)->deleteJson($url)->assertNoContent();
        $this->assertNull($message->fresh());
    }

    public function test_channel_membership_changes_need_a_channel_admin_except_self_join_and_leave(): void
    {
        $third = $this->human('member');
        $this->public->members()->create(['user_id' => $this->member->id, 'role' => 'member']);
        $url = "$this->base/channels/{$this->public->id}/members/{$third->id}";
        $this->actingAs($this->member)->putJson($url)->assertForbidden()->assertJsonPath('code', 'channel_admin_required');
        $this->actingAs($third)->putJson($url)->assertOk()->assertJsonPath('user_id', $third->id);
        $outside = User::factory()->create();
        $this->actingAs($this->author)->putJson("$this->base/channels/{$this->public->id}/members/{$outside->id}")
            ->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->actingAs($this->member)->deleteJson($url)->assertForbidden()->assertJsonPath('code', 'channel_admin_required');
        $this->actingAs($third)->deleteJson($url)->assertNoContent();
        $this->assertDatabaseMissing('channel_members', ['channel_id' => $this->public->id, 'user_id' => $third->id]);
    }

    public function test_channel_creation_uses_the_caller_and_rejects_outside_members(): void
    {
        $outside = User::factory()->create();
        $this->actingAs($this->member)->postJson("$this->base/channels", [
            'name' => 'Outside', 'type' => 'private', 'member_ids' => [$outside->id],
        ], ['Idempotency-Key' => 'outside-channel'])->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->assertDatabaseMissing('channels', ['workspace_id' => $this->workspace->id, 'name' => 'Outside']);

        $id = $this->postJson("$this->base/channels", [
            'name' => 'Team', 'type' => 'private', 'creator_id' => $this->author->id, 'member_ids' => [$this->author->id],
        ], ['Idempotency-Key' => 'team-channel'])->assertCreated()->json('id');
        $this->assertDatabaseHas('channels', ['id' => $id, 'creator_id' => $this->member->id]);
        $this->assertDatabaseHas('channel_members', ['channel_id' => $id, 'user_id' => $this->member->id, 'role' => 'admin']);
    }

    public function test_dm_endpoints_do_not_accept_forged_participants_or_leak_someone_elses_thread(): void
    {
        $id = $this->actingAs($this->author)->putJson("$this->base/direct-messages/{$this->admin->id}")->assertOk()->json('id');
        $channel = "$this->base/channels/$id";
        $this->actingAs($this->member)->getJson("$this->base/channels?type=dm&user_id={$this->author->id}")
            ->assertOk()->assertJsonCount(0, 'data');
        $this->getJson($channel)->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->getJson("$channel/messages")->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->putJson("$channel/read")->assertNotFound()->assertJsonPath('code', 'not_found');
        $new = $this->putJson("$this->base/direct-messages/{$this->admin->id}", ['user1_id' => $this->author->id])
            ->assertOk()->json('id');
        $this->assertNotSame($id, $new);
        $this->assertDatabaseHas('channel_members', ['channel_id' => $new, 'user_id' => $this->member->id]);
        $this->assertDatabaseMissing('channel_members', ['channel_id' => $new, 'user_id' => $this->author->id]);
        $this->assertSame(2, DirectMessage::count());
        $this->actingAs($this->author)->getJson($channel)->assertOk();
    }

    public function test_foreign_workspace_channels_are_invisible(): void
    {
        $other = Workspace::create(['name' => 'Other', 'slug' => 'other-channel-workspace']);
        $foreign = Channel::factory()->create(['workspace_id' => $other->id, 'type' => 'public']);
        $message = $this->message($foreign, 'elsewhere');
        $path = "$this->base/channels/{$foreign->id}";
        $this->actingAs($this->author)->getJson($path)->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->getJson("$path/messages/{$message->id}")->assertNotFound()->assertJsonPath('code', 'not_found');
        $this->getJson("$this->base/search?q=elsewhere&type=messages")->assertOk()->assertJsonCount(0, 'data');
    }

    private function human(string $role): User
    {
        $user = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $user->id, 'role' => $role]);

        return $user;
    }

    private function channel(string $type): Channel
    {
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => $type]);
        $channel->members()->create(['user_id' => $this->author->id, 'role' => 'admin']);

        return $channel;
    }

    private function message(Channel $channel, string $content): Message
    {
        return Message::factory()->create(['channel_id' => $channel->id, 'author_id' => $this->author->id, 'content' => $content]);
    }
}
