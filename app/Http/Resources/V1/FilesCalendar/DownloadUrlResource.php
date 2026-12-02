<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** A short-lived capability to retrieve one authorized version of a file. */
class DownloadUrlResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'url' => $this->resource['url'],
            'expires_at' => self::timestamp($this->resource['expires_at']),
        ];
    }
}
