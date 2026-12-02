<?php

namespace App\Http\Resources\V1;

use Illuminate\Http\Request;

/** Public first-run application state. */
class SetupResource extends V1Resource
{
    /** @return array{required: bool} */
    public function toArray(Request $request): array
    {
        return ['required' => (bool) $this->resource];
    }
}
