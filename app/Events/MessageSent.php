<?php

namespace App\Events;

use App\Models\Message;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

/** Notifies chat adapters and the versioned broadcaster of a stored message. */
class MessageSent
{
    use Dispatchable, SerializesModels;

    public function __construct(
        public Message $message,
    ) {}
}
