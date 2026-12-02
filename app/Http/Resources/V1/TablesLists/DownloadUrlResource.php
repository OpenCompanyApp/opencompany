<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Versioned downloadurl representation for the workspace tables contract. */
final class DownloadUrlResource extends V1Resource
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
