<?php

namespace App\Events;

use App\Models\Task;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

/** Reports a runtime task change to Telegram and the versioned Work listener. */
class TaskUpdated
{
    use Dispatchable, SerializesModels;

    public function __construct(
        public Task $task,
        public string $action = 'updated',
    ) {}
}
