<?php

namespace App\Http\Resources\V1\Chat;

use App\Domain\Work\Application\TaskTrace;
use App\Http\Resources\V1\V1Resource;
use App\Models\Task;
use App\Models\TaskStep;
use Illuminate\Http\Request;
use Illuminate\Support\Arr;

/** Runtime timeline for an already authorized chat response, without raw task context. */
class ResponseTaskResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Task $task */
        $task = $this->resource;

        return [
            'id' => (string) $task->id,
            'title' => $task->title,
            'status' => $task->status,
            'agent' => $task->agent ? new ParticipantResource($task->agent) : null,
            'trigger_message_id' => $task->trigger_message_id,
            'created_at' => self::timestamp($task->created_at),
            'updated_at' => self::timestamp($task->updated_at),
            'started_at' => self::timestamp($task->started_at),
            'completed_at' => self::timestamp($task->completed_at),
            'steps' => $task->steps->map(fn (TaskStep $step) => $this->step($step))->values(),
            'result' => (object) Arr::only(TaskTrace::result($task->result) ?? [], [
                'prompt_tokens', 'completion_tokens', 'total_prompt_tokens', 'total_completion_tokens',
                'tool_calls_count', 'generation_time_ms', 'tokens_per_second', 'cache_read_tokens',
                'cache_write_tokens', 'error',
            ]),
        ];
    }

    /** @return array<string, mixed> */
    private function step(TaskStep $step): array
    {
        $stored = $step->getAttribute('metadata');
        $metadata = TaskTrace::step(is_array($stored) ? $stored : null) ?? [];
        if (array_key_exists('durationMs', $metadata) && ! array_key_exists('duration_ms', $metadata)) {
            $metadata['duration_ms'] = $metadata['durationMs'];
        }

        return [
            'id' => (string) $step->id,
            'description' => TaskTrace::text($step->description),
            'status' => $step->status,
            'step_type' => $step->step_type,
            'metadata' => (object) Arr::only($metadata, [
                'tool', 'tool_name', 'icon', 'arguments', 'result', 'code_meta', 'duration_ms',
            ]),
        ];
    }
}
