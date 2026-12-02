<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use App\Models\Task;
use Illuminate\Http\Request;

/**
 * Run history exposes a stable summary of the task runtime's result.
 *
 * @mixin Task
 */
final class RoutineRunResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $agent = $this->agent;
        $error = $this->result['error'] ?? null;
        $result = $this->result;
        $duration = $result['execution_time_ms'] ?? $result['generation_time_ms'] ?? null;

        return [
            'id' => (string) $this->id,
            'title' => $this->title,
            'status' => $this->status,
            'run_number' => isset($this->context['run_number']) ? (int) $this->context['run_number'] : null,
            'routine_version' => isset($this->context['routine_version']) ? (int) $this->context['routine_version'] : null,
            'agent_name' => $agent !== null && $agent->workspace_id === $this->workspace_id ? $agent->name : null,
            'started_at' => self::timestamp($this->started_at),
            'completed_at' => self::timestamp($this->completed_at),
            'created_at' => self::timestamp($this->created_at),
            'result' => $result === null ? null : [
                'error' => is_array($error) ? ($error['message'] ?? null) : $error,
                'output' => $result['output'] ?? $result['response'] ?? null,
                'duration_ms' => is_numeric($duration) ? (float) $duration : null,
            ],
        ];
    }
}
