<?php

namespace App\Http\Resources\V1\Trash;

use App\Http\Resources\V1\V1Resource;
use App\Models\WorkspaceFile;
use Illuminate\Http\Request;

/** Minimal trash metadata. Content and download capabilities remain private. */
final class TrashEntryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record instanceof WorkspaceFile ? ($record->metadata['trash']['original_name'] ?? $record->name) : $record->name,
            'deleted_at' => self::timestamp($record->deleted_at),
            'purge_in_progress' => $record instanceof WorkspaceFile && $record->purge_started_at !== null,
        ];
    }
}
