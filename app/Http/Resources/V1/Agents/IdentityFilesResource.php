<?php

namespace App\Http\Resources\V1\Agents;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** The fixed-size prompt document set belonging to one agent. */
class IdentityFilesResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['files' => IdentityFileResource::collection($this->resource)];
    }
}
