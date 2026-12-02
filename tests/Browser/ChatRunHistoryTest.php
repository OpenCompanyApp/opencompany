<?php

use App\Models\Channel;
use App\Models\ChannelMember;
use App\Models\Message;
use App\Models\User;
use Illuminate\Support\Str;

it('renders a persisted chat answer', function () {
    $user = User::factory()->create(['name' => 'Browser User']);
    $agent = User::factory()->agent('manager')->create(['id' => 'a-browser', 'name' => 'Atlas']);
    $workspace = app('currentWorkspace');

    $this->actingAs($user);

    $channel = Channel::create([
        'id' => 'browser-chat',
        'workspace_id' => $workspace->id,
        'name' => 'browser-chat',
        'type' => 'public',
        'creator_id' => $user->id,
    ]);

    ChannelMember::create([
        'channel_id' => $channel->id,
        'user_id' => $user->id,
        'role' => 'admin',
        'joined_at' => now(),
    ]);

    Message::create([
        'id' => Str::uuid()->toString(),
        'channel_id' => $channel->id,
        'author_id' => $user->id,
        'content' => '@Atlas browser QA prompt',
        'timestamp' => now()->subMinute(),
        'source' => 'app',
    ]);

    Message::create([
        'id' => Str::uuid()->toString(),
        'channel_id' => $channel->id,
        'author_id' => $agent->id,
        'content' => 'QA_PEST_BROWSER_CHAT_OK',
        'timestamp' => now(),
        'source' => 'agent',
    ]);

    $this->visit('/w/test/chat')
        ->wait(0.5)
        ->assertSee('browser-chat')
        ->assertSee('QA_PEST_BROWSER_CHAT_OK');
});
