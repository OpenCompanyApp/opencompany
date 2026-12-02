<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Canonical numeric usage metrics independent of the SQL driver's decimal casts. */
class TokenUsageResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'summary' => $this->bucket($this->resource['summary']),
            'daily' => $this->resource['timeSeries']->map(fn ($row) => ['date' => $row->date] + $this->bucket($row)),
            'agents' => $this->resource['byAgent']->map(fn ($row) => [
                'agent_id' => $row->agent_id,
                'agent_name' => $row->agent_name,
                'agent_avatar' => $row->agent_avatar,
                'agent_type' => $row->agent_type,
            ] + $this->bucket($row)),
            'models' => $this->resource['byModel']->map(fn ($row) => [
                'model' => $row->model,
                'provider' => $row->provider,
            ] + $this->bucket($row)),
            'sources' => $this->resource['bySource']->map(fn ($row) => ['source' => $row->source] + $this->bucket($row)),
        ];
    }

    /**
     * Usage rows have the same metric names across every grouping.
     *
     * @return array<string, int|float|null>
     */
    private function bucket(object $row): array
    {
        return [
            'count' => (int) ($row->total_tasks ?? $row->task_count ?? 0),
            'prompt_tokens' => (int) ($row->total_prompt_tokens ?? $row->prompt_tokens ?? 0),
            'completion_tokens' => (int) ($row->total_completion_tokens ?? $row->completion_tokens ?? 0),
            'cache_read_tokens' => isset($row->total_cache_read_tokens) || isset($row->cache_read_tokens)
                ? (int) ($row->total_cache_read_tokens ?? $row->cache_read_tokens) : null,
            'cache_write_tokens' => isset($row->total_cache_write_tokens) ? (int) $row->total_cache_write_tokens : null,
            'tool_calls' => isset($row->total_tool_calls) ? (int) $row->total_tool_calls : null,
            'avg_generation_time_ms' => isset($row->avg_generation_time_ms) ? (int) $row->avg_generation_time_ms : null,
            'avg_tokens_per_second' => isset($row->avg_tokens_per_second) ? (float) $row->avg_tokens_per_second : null,
            'estimated_cost_usd' => isset($row->estimated_cost_usd) ? (float) $row->estimated_cost_usd : null,
            'actual_cost_usd' => isset($row->actual_cost_usd) ? (float) $row->actual_cost_usd : null,
        ];
    }
}
