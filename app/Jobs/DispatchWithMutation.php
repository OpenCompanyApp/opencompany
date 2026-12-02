<?php

namespace App\Jobs;

use Illuminate\Foundation\Bus\PendingDispatch;
use Illuminate\Support\Facades\DB;

/**
 * Insert work in the same commit when the default queue shares this database.
 * The queue worker can only reserve committed rows. Other queue drivers must
 * defer their publish until after the mutation commits.
 */
final class DispatchWithMutation
{
    /** Configure the dispatch before the PendingDispatch is released. */
    public static function configure(PendingDispatch $dispatch): void
    {
        $connection = config('queue.default');
        $settings = config("queue.connections.{$connection}");
        if (($settings['driver'] ?? null) === 'database'
            && ($settings['connection'] ?? DB::getDefaultConnection()) === DB::getDefaultConnection()) {
            $dispatch->beforeCommit();

            return;
        }

        $dispatch->afterCommit();
    }
}
