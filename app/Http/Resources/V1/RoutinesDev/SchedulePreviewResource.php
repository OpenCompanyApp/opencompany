<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** A preview resolves cron wall times into UTC instants for any client. */
final class SchedulePreviewResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['next_runs' => array_map(self::timestamp(...), $this->resource)];
    }
}
