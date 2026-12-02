<?php

namespace App\Domain\People\Application;

use App\Events\PersonPresenceUpdated;
use App\Models\User;
use Illuminate\Support\Facades\DB;

/** Records a heartbeat and publishes status transitions to the member's workspaces. */
class UpdatePresence
{
    public function handle(User $person, ?string $presence): User
    {
        [$person, $changed] = DB::transaction(function () use ($person, $presence): array {
            // Parallel tabs can deliver heartbeats with the same timestamp.
            // Compare against the locked row before the update rather than
            // Eloquent's last change set, which can survive a no-op save.
            $current = User::query()->lockForUpdate()->findOrFail($person->id);
            $changed = $current->presence !== $presence;
            $current->update(['presence' => $presence, 'last_seen_at' => now()]);

            return [$current, $changed];
        });
        if ($changed) {
            safeBroadcast(new PersonPresenceUpdated($person), 'person presence');
        }

        return $person;
    }
}
