<?php

namespace App\Listeners;

use App\Events\VersionedAgentStatusUpdated;
use App\Events\AgentStatusUpdated;

/** Carries the existing runtime status signal to versioned subscribers during migration. */
class BroadcastVersionedAgentStatus
{
    public function handle(AgentStatusUpdated $event): void
    {
        safeBroadcast(new VersionedAgentStatusUpdated($event->agent), 'versioned agent status');
    }
}
