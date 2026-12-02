<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\DataTableColumn;
use Illuminate\Http\Request;

/** Versioned column representation for the workspace tables contract. */
final class ColumnResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTableColumn $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'table_id' => (string) $record->table_id,
            'name' => $record->name,
            'type' => $record->type,
            'options' => $record->options === null ? null : (object) $record->options,
            'order' => (int) $record->order,
            'required' => (bool) $record->required,
        ];
    }
}
