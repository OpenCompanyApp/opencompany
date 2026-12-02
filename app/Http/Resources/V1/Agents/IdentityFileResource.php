<?php

namespace App\Http\Resources\V1\Agents;

use App\Http\Resources\V1\V1Resource;
use App\Models\Document;
use Illuminate\Http\Request;

/** A prompt file, addressed by its stable kind within the agent. */
class IdentityFileResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Document $file */
        $file = $this->resource;

        return [
            'id' => (string) $file->id,
            'kind' => strtolower(pathinfo($file->title, PATHINFO_FILENAME)),
            'title' => $file->title,
            'content' => $file->content ?? '',
            'updated_at' => self::timestamp($file->updated_at),
        ];
    }
}
