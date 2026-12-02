<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Summarizes the current health and repair backlog for the chosen bot. */
class TelegramDiagnosticsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $metrics = $this->resource['metrics'];

        return [
            'profile' => (new TelegramProfileResource($this->resource['profile']))->resolve($request),
            'failed_receipts_24h' => (int) $metrics['failed_receipts_24h'],
            'failed_deliveries_24h' => (int) $metrics['failed_deliveries_24h'],
            'stale_health_profile' => (bool) $metrics['stale_health_profile'],
            'repair_candidate_count' => array_sum(array_map(
                fn (mixed $value): int => is_array($value) && array_is_list($value) ? count($value) : (int) ! empty($value),
                $this->resource['repair_candidates'],
            )),
        ];
    }
}
