<?php

namespace App\Listeners;

use App\Events\VersionedAgentStatusUpdated;
use App\Events\AgentStatusUpdated;

/** Publishes the versioned agent status signal after runtime status changes. */
class BroadcastVersionedAgentStatus
{
    public function handle(AgentStatusUpdated $event): void
    {
        safeBroadcast(new VersionedAgentStatusUpdated($event->agent), 'versioned agent status');
    }
}
