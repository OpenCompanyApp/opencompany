<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** User-facing outcome of a workspace command. */
class CommandResultResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        return ['message' => $this->resource];
    }
}
