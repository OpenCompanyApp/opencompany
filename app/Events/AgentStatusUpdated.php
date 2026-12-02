<?php

namespace App\Events;

use App\Models\User;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

/** Reports a runtime status change to the versioned agent listener. */
class AgentStatusUpdated
{
    use Dispatchable, SerializesModels;

    public function __construct(
        public User $agent,
    ) {}
}
