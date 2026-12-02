<?php

namespace App\Domain\People\Application;

use App\Events\PersonPresenceUpdated;
use App\Models\User;

/** Records a heartbeat and publishes status transitions to the member's workspaces. */
class UpdatePresence
{
    public function handle(User $person, ?string $presence): User
    {
        $person->update(['presence' => $presence, 'last_seen_at' => now()]);

        if ($person->wasChanged('presence')) {
            safeBroadcast(new PersonPresenceUpdated($person), 'person presence');
        }

        return $person;
    }
}
