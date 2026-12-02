<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Short-lived capability for reading one version of an attachment. */
class AttachmentDownloadGrantResource extends V1Resource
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
