<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\ListStatus;
use Illuminate\Http\Request;

/** Versioned status representation for the workspace lists contract. */
final class StatusResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ListStatus $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record->name,
            'slug' => $record->slug,
            'color' => $record->color,
            'icon' => $record->icon,
            'is_done' => $record->is_done,
            'is_default' => $record->is_default,
            'position' => (int) $record->position,
        ];
    }
}
