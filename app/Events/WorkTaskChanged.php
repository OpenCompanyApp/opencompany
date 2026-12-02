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

    private array $task;

    public function __construct(Task $task, private string $action)
    {
        $this->workspaceId = (string) $task->workspace_id;
        $this->task = [
            'id' => (string) $task->id,
            'status' => $task->status,
            'title' => $task->title,
            'parent_task_id' => $task->parent_task_id,
        ];
    }

    public function broadcastOn(): array
    {
        return [
            new PrivateChannel('workspace.'.$this->workspaceId.'.tasks'),
            new PrivateChannel('task.'.$this->task['id']),
        ];
    }

    public function broadcastAs(): string
    {
        return 'task.updated';
    }

    public function broadcastWith(): array
    {
        return ['action' => $this->action, 'task' => $this->task];
    }
}
