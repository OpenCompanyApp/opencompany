<?php

namespace App\Http\Resources\V1\Work;

use App\Domain\Work\Application\TaskTrace;
use App\Domain\Vfs\OpenCompany\Approvals\VfsSecretRedactor;
use App\Models\Task;
use Illuminate\Http\Request;

/** Extends the summary with the trace, runtime context and related work. */
class TaskDetailResource extends TaskResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Task $task */
        $task = $this->resource;

        return [
            ...parent::toArray($request),
            'context' => VfsSecretRedactor::redact($task->context),
            'result' => TaskTrace::result($task->result),
            'channel' => $task->channel ? ['id' => $task->channel->id, 'name' => $task->channel->name] : null,
            'list_item' => $task->listItem ? ['id' => $task->listItem->id, 'title' => $task->listItem->title] : null,
            'parent_task' => $task->parentTask ? new TaskResource($task->parentTask) : null,
            'subtasks' => TaskResource::collection($task->subtasks),
            'steps' => TaskStepResource::collection($task->steps),
            'run' => $task->agentRun ? new AgentRunResource($task->agentRun) : null,
        ];
    }
}
