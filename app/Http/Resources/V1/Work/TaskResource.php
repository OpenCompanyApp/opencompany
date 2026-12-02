<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use App\Models\Task;
use Illuminate\Http\Request;

/** A task summary suitable for workspace lists and subtask lists. */
class TaskResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Task $row */
        $row = $this->resource;

        return [
            'id' => $row->id,
            'title' => $row->title,
            'description' => $row->description,
            'type' => $row->type,
            'status' => $row->status,
            'priority' => $row->priority,
            'source' => $row->source,
            'subtask_count' => (int) $row->subtasks_count,
            'step_count' => (int) $row->steps_count,
            'completed_step_count' => (int) $row->getAttribute('completed_steps_count'),
            'agent_id' => $row->agent_id,
            'requester_id' => $row->requester_id,
            'channel_id' => $row->channel_id,
            'list_item_id' => $row->list_item_id,
            'parent_task_id' => $row->projectedParentId(),
            'created_at' => self::timestamp($row->created_at),
            'updated_at' => self::timestamp($row->updated_at),
            'started_at' => self::timestamp($row->started_at),
            'completed_at' => self::timestamp($row->completed_at),
            'due_at' => self::timestamp($row->due_at),
            'agent' => $row->agent ? new WorkActorResource($row->agent) : null,
            'requester' => $row->requester ? new WorkActorResource($row->requester) : null,
        ];
    }
}
