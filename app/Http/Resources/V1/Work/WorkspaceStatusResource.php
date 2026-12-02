<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Workspace totals and current agent activity. */
class WorkspaceStatusResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return $this->resource;
    }
}
