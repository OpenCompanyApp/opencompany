<?php

namespace Database\Seeders\E2E;

use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\Message;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Chat fixtures for the backend-neutral browser smoke. */
class ChatSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $owner = User::where('email', 'owner@example.test')->firstOrFail();
        $peer = User::firstOrCreate(['email' => 'chat-peer@example.test'], [
            'id' => Str::uuid()->toString(),
            'name' => 'Chat Peer',
            'type' => 'human',
            'email_verified_at' => now(),
        ]);
        $workspace->members()->syncWithoutDetaching([$peer->id => ['id' => Str::uuid()->toString(), 'role' => 'member']]);

        $channel = Channel::firstOrCreate([
            'id' => 'chat-e2e-lobby',
            'workspace_id' => $workspace->id,
        ], [
            'name' => 'chat-lobby',
            'type' => 'public',
            'creator_id' => $owner->id,
        ]);
        $channel->members()->firstOrCreate(['user_id' => $owner->id], ['role' => 'admin']);

        Message::firstOrCreate(['id' => 'chat-e2e-welcome', 'channel_id' => $channel->id], [
            'author_id' => $peer->id,
            'content' => 'Welcome to the chat lobby.',
            'timestamp' => now(),
        ]);

        // A linked result beyond the first history page proves that opening the
        // latest conversation alone does not satisfy message navigation.
        $archive = Channel::firstOrCreate([
            'id' => 'chat-e2e-archive',
            'workspace_id' => $workspace->id,
        ], [
            'name' => 'chat-archive',
            'type' => 'public',
            'creator_id' => $owner->id,
        ]);
        $archive->members()->firstOrCreate(['user_id' => $owner->id], ['role' => 'admin']);
        $start = now()->subDay();
        for ($offset = 0; $offset <= 50; $offset++) {
            Message::firstOrCreate(['id' => "chat-e2e-archive-{$offset}", 'channel_id' => $archive->id], [
                'author_id' => $peer->id,
                'content' => $offset === 0 ? 'Original archive kickoff' : "Archive follow-up {$offset}",
                'timestamp' => $start->copy()->addSeconds($offset),
            ]);
        }

        $agent = User::where('workspace_id', $workspace->id)->where('name', 'Test Agent')->firstOrFail();
        foreach (['light', 'dark'] as $mode) {
            ApprovalRequest::firstOrCreate([
                'workspace_id' => $workspace->id,
                'title' => "Review chat request ({$mode})",
            ], [
                'id' => Str::uuid()->toString(),
                'channel_id' => $channel->id,
                'requester_id' => $agent->id,
                'type' => 'action',
                'description' => 'Review the next step from this conversation.',
                'status' => 'pending',
            ]);
        }
    }
}
