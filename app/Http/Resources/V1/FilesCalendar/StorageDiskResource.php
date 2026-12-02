<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Disk summary safe for workspace members who use the file picker. */
class StorageDiskResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->resource->id,
            'name' => $this->resource->name,
            'driver' => $this->resource->driver,
            'is_default' => $this->resource->is_default,
            'enabled' => $this->resource->enabled,
            'file_count' => $this->resource->files_count ?? $this->resource->files()->count(),
            'created_at' => self::timestamp($this->resource->created_at),
        ];
    }
}
