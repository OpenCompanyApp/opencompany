<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;
use Illuminate\Support\Arr;
use Illuminate\Support\Carbon;

/** Chat diagnostics over the existing workspace snapshot, with normalized timestamps. */
class StatusResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $snapshot = $this->resource;
        if ($snapshot['conversation'] !== null) {
            $conversation = $snapshot['conversation'];
            foreach (['last_run' => ['started_at', 'completed_at', 'updated_at'], 'summary' => ['last_compacted_at', 'circuit_open_until']] as $group => $fields) {
                if ($conversation[$group] !== null) {
                    foreach ($fields as $field) {
                        $value = $conversation[$group][$field];
                        $conversation[$group][$field] = $value === null ? null : self::timestamp(Carbon::parse($value));
                    }
                }
            }
            if ($conversation['context'] !== null) {
                $conversation['context'] = Arr::only($conversation['context'], [
                    'provider', 'model', 'context_window', 'effective_window', 'raw_message_tokens',
                    'adjusted_message_tokens', 'compaction_threshold', 'percent_left', 'is_above_warning',
                    'is_above_compaction', 'is_at_blocking_limit',
                ]);
            }
            $snapshot['conversation'] = $conversation;
        }

        return $snapshot;
    }
}
