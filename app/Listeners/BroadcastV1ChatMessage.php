<?php

namespace App\Listeners;

use App\Events\ChatMessageChanged;
use App\Events\MessageSent;
use Illuminate\Contracts\Events\ShouldHandleEventsAfterCommit;

/**
 * Publishes the v1 create signal for every producer, including agent replies
 * and bridges. The existing MessageSent broadcaster still serves old clients.
 */
class BroadcastV1ChatMessage implements ShouldHandleEventsAfterCommit
{
    public function handle(MessageSent $event): void
    {
        $message = $event->message;
        safeBroadcast(new ChatMessageChanged('message.created', $message->channel_id, $message->id), 'v1 chat message created');
    }
}
