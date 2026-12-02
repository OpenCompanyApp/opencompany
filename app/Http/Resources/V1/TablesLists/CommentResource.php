<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\ListItemComment;
use Illuminate\Http\Request;

/** Versioned comment representation for the workspace lists contract. */
final class CommentResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ListItemComment $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'item_id' => $record->list_item_id,
            'author_id' => $record->author_id,
            'parent_id' => $record->parent_id,
            'content' => $record->content,
            'created_at' => self::timestamp($record->created_at),
            'updated_at' => self::timestamp($record->updated_at),
        ];
    }
}
