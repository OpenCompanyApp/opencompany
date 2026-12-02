<?php

namespace App\Events;

use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

/** Transient typing state from a channel participant who is allowed to post. */
class ChatTypingChanged implements ShouldBroadcastNow
{
    public function __construct(
        private readonly string $channelId,
        private readonly string $userId,
        private readonly bool $isTyping,
    ) {}

    public function broadcastOn(): PrivateChannel
    {
        return new PrivateChannel('chat.'.$this->channelId);
    }

    public function broadcastAs(): string
    {
        return 'channel.typing';
    }

    /** @return array{channel_id: string, user_id: string, is_typing: bool} */
    public function broadcastWith(): array
    {
        return ['channel_id' => $this->channelId, 'user_id' => $this->userId, 'is_typing' => $this->isTyping];
    }
}
