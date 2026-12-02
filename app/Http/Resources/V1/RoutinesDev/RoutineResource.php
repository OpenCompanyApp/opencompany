<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use App\Models\Routine;
use Illuminate\Http\Request;

/**
 * A routine definition and its latest execution summary. The source version
 * identifies the executed content, independently of schedule and status edits.
 *
 * @mixin Routine
 */
final class RoutineResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        // Older rows can contain assignments from before reference validation.
        $agent = $this->agent?->workspace_id === $this->workspace_id ? $this->agent : null;

        return [
            'id' => (string) $this->id,
            'name' => $this->name,
            'description' => $this->description,
            'kind' => $this->kind,
            'built_in_key' => $this->built_in_key,
            'agent' => $agent ? ['id' => (string) $agent->id, 'name' => $agent->name] : null,
            'instructions' => $this->instructions,
            'script' => $this->script,
            'script_runtime' => $this->script_runtime,
            'script_requires_validation' => $this->isScript() && $this->script_runtime !== config('code.runtime'),
            'script_digest' => $this->script_digest,
            'script_engine_digest' => $this->script_engine_digest,
            'script_validated_at' => self::timestamp($this->script_validated_at),
            'version' => $this->version,
            'mode' => $this->mode,
            'notify' => $this->notify,
            'cron_expression' => $this->cron_expression,
            'timezone' => $this->timezone,
            'is_active' => (bool) $this->is_active,
            'last_run_at' => self::timestamp($this->last_run_at),
            'next_run_at' => self::timestamp($this->next_run_at),
            'run_count' => (int) $this->run_count,
            'consecutive_failures' => (int) $this->consecutive_failures,
            'keep_history' => (bool) $this->keep_history,
            'last_error' => $this->last_result['error'] ?? null,
        ];
    }
}
