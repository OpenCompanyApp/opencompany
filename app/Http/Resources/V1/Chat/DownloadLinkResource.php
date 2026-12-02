<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Short-lived credential scoped to one attachment. */
class DownloadLinkResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['url' => $this->resource['url'], 'expires_at' => self::timestamp($this->resource['expires_at'])];
    }
}
