<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Outcome of applying the run changelog in reverse. */
class RunReversionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return $this->resource;
    }
}
