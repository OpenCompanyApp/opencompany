<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Tells the client when it can stop polling and refresh connection metadata. */
class CodexPollResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['status' => $this->resource ? 'complete' : 'pending'];
    }
}
