<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use App\Models\AgentRunRecord;
use Illuminate\Http\Request;

/** Logical agent run state without internal delivery or credential metadata. */
class AgentRunResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var AgentRunRecord $row */
        $row = $this->resource;

        return [
            'id' => $row->id,
            'task_id' => $row->task_id,
            'agent_id' => $row->agent_id,
            'channel_id' => $row->channel_id,
            'kind' => $row->kind,
            'status' => $row->status,
            'attempt_count' => $row->attempt_count,
            'max_attempts' => $row->max_attempts,
            'created_at' => self::timestamp($row->created_at),
            'updated_at' => self::timestamp($row->updated_at),
            'started_at' => self::timestamp($row->started_at),
            'finished_at' => self::timestamp($row->finished_at),
            'cancel_requested_at' => self::timestamp($row->cancel_requested_at),
            'heartbeat_at' => self::timestamp($row->heartbeat_at),
        ];
    }
}
