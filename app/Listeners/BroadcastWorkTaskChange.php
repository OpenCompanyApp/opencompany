<?php

namespace App\Listeners;

use App\Events\TaskUpdated;
use App\Events\WorkTaskChanged;

/** Publishes runtime task changes on the authorized Work topics. */
class BroadcastWorkTaskChange
{
    public function handle(TaskUpdated $event): void
    {
        safeBroadcast(new WorkTaskChanged($event->task), 'public task change');
    }
}
