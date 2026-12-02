<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Versioned importresult representation for the workspace tables contract. */
final class ImportResultResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'imported_count' => $this->resource['imported_count'],
        ];
    }
}
