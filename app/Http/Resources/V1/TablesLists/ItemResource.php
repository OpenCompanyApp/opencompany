<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\ListItem;
use Illuminate\Http\Request;

/** Versioned item representation for the workspace lists contract. */
final class ItemResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ListItem $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'parent_id' => $record->parent_id,
            'is_folder' => $record->is_folder,
            'title' => $record->title,
            'description' => $record->description ?? '',
            'status' => $record->status,
            'priority' => $record->priority,
            'assignee_id' => $record->assignee_id,
            'creator_id' => $record->creator_id,
            'channel_id' => $record->channel_id,
            'collaborator_ids' => $record->collaboratorPivots->pluck('user_id')->values()->all(),
            'position' => (int) $record->position,
            'estimated_cost' => $record->getAttribute('estimated_cost') === null ? null : (float) $record->getAttribute('estimated_cost'),
            'due_date' => $record->due_date?->format('Y-m-d'),
            'completed_at' => self::timestamp($record->completed_at),
            'created_at' => self::timestamp($record->created_at),
            'updated_at' => self::timestamp($record->updated_at),
            'deleted_at' => self::timestamp($record->deleted_at),
        ];
    }
}
