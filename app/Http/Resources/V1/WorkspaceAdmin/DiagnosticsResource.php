<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;
use Illuminate\Support\Carbon;

/** Normalizes timestamps in the diagnostics snapshot without changing the legacy API. */
class DiagnosticsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $snapshot = $this->resource;
        $date = static fn ($value) => $value === null ? null : Carbon::parse($value)->utc()->toISOString();
        $snapshot['compaction']['latest_at'] = $date($snapshot['compaction']['latest_at']);
        $snapshot['queue']['oldest_open_at'] = $date($snapshot['queue']['oldest_open_at']);
        if ($snapshot['queue']['worker_heartbeat'] !== null) {
            $snapshot['queue']['worker_heartbeat']['at'] = $date($snapshot['queue']['worker_heartbeat']['at']);
        }

        foreach ([
            ['queue', 'recent_failures', ['failed_at']],
            ['routines', 'items', ['last_run_at', 'next_run_at']],
            ['mcp_servers', 'items', ['tools_discovered_at']],
            ['agents', 'items', ['last_active']],
        ] as [$group, $list, $fields]) {
            $snapshot[$group][$list] = collect($snapshot[$group][$list])->map(function (array $item) use ($fields, $date): array {
                foreach ($fields as $field) {
                    $item[$field] = $date($item[$field]);
                }

                return $item;
            })->all();
        }
        foreach ($snapshot['logs'] as &$log) {
            // The platform log line format includes a timestamp, but old
            // deployments may write it without a timezone.
            $log['timestamp'] = $date($log['timestamp']);
        }

        return $snapshot;
    }
}
