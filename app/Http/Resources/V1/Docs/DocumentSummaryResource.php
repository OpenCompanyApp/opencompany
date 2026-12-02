<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\Document;
use Illuminate\Http\Request;

/** Tree and search metadata. Full content is fetched separately when a document opens. */
class DocumentSummaryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Document $document */
        $document = $this->resource;

        return [
            'id' => (string) $document->id,
            'title' => $document->title,
            'parent_id' => $document->parent_id === null ? null : (string) $document->parent_id,
            'is_folder' => $document->is_folder,
            'is_system' => $document->is_system,
            'color' => $document->color,
            'icon' => $document->icon,
            'author' => $document->author === null ? null : new ActorResource($document->author),
            'created_at' => self::timestamp($document->created_at),
            'updated_at' => self::timestamp($document->updated_at),
            'deleted_at' => self::timestamp($document->deleted_at),
        ];
    }
}
