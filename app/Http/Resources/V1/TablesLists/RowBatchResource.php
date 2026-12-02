<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Versioned rowbatch representation for the workspace tables contract. */
final class RowBatchResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'rows' => RowResource::collection($this->resource),
        ];
    }
}
