<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\DataTableRow;
use Illuminate\Http\Request;

/** Versioned row representation for the workspace tables contract. */
final class RowResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTableRow $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'table_id' => (string) $record->table_id,
            'data' => (object) ($record->data ?? []),
            'created_by' => $record->created_by,
            'created_at' => self::timestamp($record->created_at),
            'updated_at' => self::timestamp($record->updated_at),
            'deleted_at' => self::timestamp($record->deleted_at),
        ];
    }
}
