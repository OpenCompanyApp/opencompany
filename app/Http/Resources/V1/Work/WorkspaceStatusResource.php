<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Workspace totals and current activity, optionally with a chat-local snapshot. */
class WorkspaceStatusResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        return $this->resource;
    }
}
