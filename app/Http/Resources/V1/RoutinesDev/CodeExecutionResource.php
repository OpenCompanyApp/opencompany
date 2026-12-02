<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use App\Services\CodeExecutionResult;
use Illuminate\Http\Request;

/** Sandbox outcome. A compile or runtime diagnostic is a successful HTTP response. */
final class CodeExecutionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var CodeExecutionResult $result */
        $result = $this->resource;
        $error = $result->error;

        return [
            'id' => $result->executionId,
            'validated_only' => $result->validatedOnly,
            'output' => $result->output,
            'output_truncated' => $result->outputTruncated,
            'return_value' => $result->result,
            'execution_time_ms' => $result->executionTime,
            'cpu_time_ms' => $result->cpuTime,
            'peak_memory_bytes' => $result->peakMemoryUsage,
            'error' => $error === null ? null : [
                'type' => $error['type'],
                'message' => $error['message'],
                'line' => $error['line'] ?? null,
                'column' => $error['column'] ?? null,
                'suggestion' => $error['suggestion'] ?? null,
                'retryable' => (bool) ($error['retryable'] ?? false),
                'effect_status' => $error['effectStatus'] ?? 'none',
            ],
        ];
    }
}
