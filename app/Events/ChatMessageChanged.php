<?php

namespace App\Events;

use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

/** A v1 chat invalidation. Subscribers fetch the current authorized resource. */
class ChatMessageChanged implements ShouldBroadcastNow
{
    public function __construct(
        private readonly string $name,
        private readonly string $channelId,
        private readonly string $messageId,
    ) {}

    public function broadcastOn(): PrivateChannel
    {
        return new PrivateChannel('chat.'.$this->channelId);
    }

    public function broadcastAs(): string
    {
        return $this->name;
    }

    /** @return array{channel_id: string, message_id: string} */
    public function broadcastWith(): array
    {
        return ['channel_id' => $this->channelId, 'message_id' => $this->messageId];
    }
}
