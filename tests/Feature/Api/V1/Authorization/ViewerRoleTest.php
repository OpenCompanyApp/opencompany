<?php

namespace Tests\Feature\Api\V1\Authorization;

use App\Models\Channel;
use App\Models\User;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Workspace viewers can read content and cannot mutate it (GIN-1197). */
class ViewerRoleTest extends TestCase
{
    use RefreshDatabase;

    public function test_viewer_reads_but_cannot_write_workspace_content(): void
    {
        $base = "/api/v1/workspaces/{$this->workspace->id}";
        $viewer = User::factory()->create();
        $membership = WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $viewer->id, 'role' => 'viewer']);
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'public']);
        $peer = User::factory()->create();
        $peerMember = $channel->members()->create(['user_id' => $peer->id, 'role' => 'member']);
        $channelMember = $channel->members()->create(['user_id' => $viewer->id, 'role' => 'member']);

        $this->actingAs($viewer)->getJson("$base/channels")->assertOk();
        $this->getJson("$base/channels/{$channel->id}/messages")->assertOk();

        foreach ([
            ["$base/channels/{$channel->id}/messages", ['content' => 'hi']],
            ["$base/tasks", ['title' => 'Forbidden task']],
            ["$base/tables", ['name' => 'Forbidden table']],
        ] as [$url, $body]) {
            $this->postJson($url, $body, ['Idempotency-Key' => (string) Str::uuid()])
                ->assertForbidden()->assertJsonPath('code', 'role_read_only');
        }
        $this->assertDatabaseMissing('messages', ['channel_id' => $channel->id, 'author_id' => $viewer->id]);
        $this->assertDatabaseMissing('tasks', ['workspace_id' => $this->workspace->id, 'title' => 'Forbidden task']);
        $this->assertDatabaseMissing('data_tables', ['workspace_id' => $this->workspace->id, 'name' => 'Forbidden table']);

        // A forged target cannot change whose membership read marker is updated.
        $this->assertNull($channelMember->fresh()->last_read_at);
        $this->putJson("$base/channels/{$channel->id}/read", ['user_id' => $peer->id])->assertNoContent();
        $this->assertNotNull($channelMember->fresh()->last_read_at);
        $this->assertNull($peerMember->fresh()->last_read_at);

        $url = "$base/members/{$membership->id}";
        $administrator = User::factory()->create();
        $this->actingAs($administrator)->patchJson($url, ['role' => 'member'])->assertOk();
        $this->actingAs($administrator)->patchJson($url, ['role' => 'viewer'])->assertOk()->assertJsonPath('role', 'viewer');
        $this->assertSame('viewer', $membership->fresh()->role);
    }
}
