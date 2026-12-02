<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** File metadata with a workspace-bound cookie download URL and no storage credentials. */
class FileResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $file = $this->resource;
        $owner = $file->owner;

        return [
            'id' => (string) $file->id,
            'name' => $file->name,
            'description' => $file->description,
            'kind' => $file->is_folder ? 'folder' : 'file',
            'folder_id' => $file->parent_id,
            'disk_id' => $file->workspace_disk_id,
            'mime_type' => $file->is_folder ? null : $file->mime_type,
            'size_bytes' => $file->is_folder ? null : $file->size,
            'child_count' => $file->is_folder ? ($file->children_count ?? $file->children()->where('workspace_id', $file->workspace_id)->count()) : null,
            'owner' => $owner === null ? null : new ActorResource($owner),
            'created_at' => self::timestamp($file->created_at),
            'updated_at' => self::timestamp($file->updated_at),
            'download_url' => $file->is_folder ? null : route('api.v1.files.download', [
                'workspace' => $file->workspace_id,
                'file' => $file->id,
            ], false),
        ];
    }
}
