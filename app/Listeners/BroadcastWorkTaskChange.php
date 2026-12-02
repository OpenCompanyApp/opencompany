<?php

namespace App\Listeners;

use App\Events\TaskUpdated;
use App\Events\WorkTaskChanged;

/** Translates runtime and legacy task notifications into the public topic. */
class BroadcastWorkTaskChange
{
    public function handle(TaskUpdated $event): void
    {
        safeBroadcast(new WorkTaskChanged($event->task, $event->action), 'public task change');
    }
}
