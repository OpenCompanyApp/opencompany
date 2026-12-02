<?php

namespace Tests\Feature\Api\V1\Authorization;

use App\Models\Channel;
use App\Models\DirectMessage;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Queue;
use Tests\TestCase;

/** A real workspace peer is required before opening or posting to a DM. */
class DirectMessageAuthorizationTest extends TestCase
{
    use RefreshDatabase;

    public function test_self_foreign_and_unknown_peers_cannot_create_a_direct_message(): void
    {
        Queue::fake();
        $base = "/api/v1/workspaces/{$this->workspace->id}/direct-messages";
        $actor = User::factory()->create();
        $foreign = Workspace::create(['name' => 'Other', 'slug' => 'other-dm-workspace']);
        $human = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $foreign->id, 'user_id' => $human->id, 'role' => 'member']);
        $agent = User::factory()->agent()->create(['workspace_id' => $foreign->id]);

        $this->actingAs($actor)->putJson("$base/{$actor->id}")->assertUnprocessable()
            ->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors('participant');
        foreach ([$human->id, $agent->id, 'unknown'] as $peer) {
            $this->putJson("$base/$peer")->assertNotFound()->assertJsonPath('code', 'not_found');
        }

        $this->assertSame(0, DirectMessage::count());
        $this->assertSame(0, Channel::where('type', 'dm')->count());
        Queue::assertNothingPushed();
    }

    public function test_opening_the_same_workspace_peer_reuses_the_conversation(): void
    {
        $base = "/api/v1/workspaces/{$this->workspace->id}/direct-messages";
        $actor = User::factory()->create();
        $peer = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $peer->id, 'role' => 'member']);

        $url = "$base/{$peer->id}";
        $id = $this->actingAs($actor)->putJson($url)->assertOk()
            ->assertJsonFragment(['id' => $peer->id])->json('id');
        $this->putJson($url)->assertOk()->assertJsonPath('id', $id);
        $this->assertSame(1, DirectMessage::where('workspace_id', $this->workspace->id)->count());
    }
}
