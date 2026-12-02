<?php

namespace App\Http\Resources\V1;

use Illuminate\Http\Request;

/** Preserves the Pusher protocol fields returned by the shared channel authorizer. */
class RealtimeAuthResource extends V1Resource
{
    /** @return array<string, string> */
    public function toArray(Request $request): array
    {
        return $this->resource;
    }
}
