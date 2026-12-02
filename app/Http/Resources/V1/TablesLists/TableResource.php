<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\DataTable;
use Illuminate\Http\Request;

/** Versioned table representation for the workspace tables contract. */
final class TableResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTable $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record->name,
            'description' => $record->description,
            'icon' => $record->icon,
            'created_by' => $record->created_by,
            'created_at' => self::timestamp($record->created_at),
            'updated_at' => self::timestamp($record->updated_at),
        ];
    }
}
