<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Small person or agent identity suitable for calendar and file metadata. */
class FileCalendarPersonResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->resource->id,
            'name' => $this->resource->name,
            'avatar_url' => $this->resource->avatar,
            'type' => $this->resource->type,
        ];
    }
}
