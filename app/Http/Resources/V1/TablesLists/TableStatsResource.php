<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\DataTable;
use Illuminate\Http\Request;

/** Versioned tablestats representation for the workspace tables contract. */
final class TableStatsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTable $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'column_count' => (int) $record->columns_count,
            'row_count' => (int) $record->rows_count,
        ];
    }
}
