<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** The number of valid VEVENTs persisted by a synchronous import. */
class CalendarImportResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        return ['imported_count' => $this->resource];
    }
}
