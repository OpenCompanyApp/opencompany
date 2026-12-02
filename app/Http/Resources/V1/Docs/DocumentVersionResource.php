<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\DocumentVersion;
use Illuminate\Http\Request;

/** Immutable saved content and its original format. */
class DocumentVersionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DocumentVersion $version */
        $version = $this->resource;

        return [
            'id' => (string) $version->id,
            'document_id' => (string) $version->document_id,
            'title' => $version->title,
            'content' => $version->content,
            'content_format' => $version->content_format ?? 'markdown',
            'version_number' => (int) $version->version_number,
            'change_description' => $version->change_description,
            'author' => $version->author === null ? null : new ActorResource($version->author),
            'created_at' => self::timestamp($version->created_at),
        ];
    }
}
