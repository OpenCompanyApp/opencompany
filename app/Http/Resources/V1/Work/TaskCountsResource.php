<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Root task counters independent of list filters. */
class TaskCountsResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        return $this->resource;
    }
}
