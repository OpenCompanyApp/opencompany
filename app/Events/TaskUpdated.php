<?php

namespace App\Events;

use App\Models\Task;
use Illuminate\Broadcasting\InteractsWithSockets;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

class TaskUpdated implements ShouldBroadcast
{
    use Dispatchable, InteractsWithSockets, SerializesModels;

    public function __construct(
        public Task $task,
        public string $action = 'updated'
    ) {}

    public function broadcastAs(): string
    {
        return 'TaskUpdated';
    }

    public function broadcastOn(): array
    {
        return [
            new PrivateChannel('workspace.' . $this->task->workspace_id . '.tasks'),
            new PrivateChannel('task.' . $this->task->id),
        ];
    }

    /** @return array{refresh: true} */
    public function broadcastWith(): array
    {
        // Workspace subscribers may have different channel memberships.
        // Leave all record identifiers, status and content to authorized reads.
        return ['refresh' => true];
    }
}
