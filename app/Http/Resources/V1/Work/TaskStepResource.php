<?php

namespace App\Http\Resources\V1\Work;

use App\Domain\Work\Application\TaskTrace;
use App\Http\Resources\V1\V1Resource;
use App\Models\TaskStep;
use Illuminate\Http\Request;

/** A step and its redacted execution trace. */
class TaskStepResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var TaskStep $row */
        $row = $this->resource;

        return [
            'id' => $row->id,
            'task_id' => $row->task_id,
            'description' => TaskTrace::text($row->description),
            'status' => $row->status,
            'step_type' => $row->step_type,
            'created_at' => self::timestamp($row->created_at),
            'updated_at' => self::timestamp($row->updated_at),
            'started_at' => self::timestamp($row->started_at),
            'completed_at' => self::timestamp($row->completed_at),
            'metadata' => TaskTrace::step($row->metadata),
        ];
    }
}
