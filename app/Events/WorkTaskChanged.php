<?php

namespace App\Events;

use App\Models\Task;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Contracts\Events\ShouldDispatchAfterCommit;
use Illuminate\Foundation\Events\Dispatchable;

/**
 * Public task refresh signal. Capture scalars so a delayed broadcast can
 * still be delivered if the task was deleted before the worker picks it up.
 */
class WorkTaskChanged implements ShouldBroadcast, ShouldDispatchAfterCommit
{
    use Dispatchable;

    private string $workspaceId;

    private string $taskId;

    public function __construct(Task $task)
    {
        $this->workspaceId = (string) $task->workspace_id;
        $this->taskId = (string) $task->id;
    }

    /** @return list<PrivateChannel> */
    public function broadcastOn(): array
    {
        return [
            new PrivateChannel('workspace.'.$this->workspaceId.'.tasks'),
            new PrivateChannel('task.'.$this->taskId),
        ];
    }

    public function broadcastAs(): string
    {
        return 'task.updated';
    }

    /** @return array{refresh: true} */
    public function broadcastWith(): array
    {
        // Workspace subscribers may have different channel memberships.
        // Leave all record identifiers, status and content to authorized reads.
        return ['refresh' => true];
    }
}
