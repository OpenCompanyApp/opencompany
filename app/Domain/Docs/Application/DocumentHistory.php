<?php

namespace App\Domain\Docs\Application;

use App\Models\Document;
use App\Models\User;
use Illuminate\Support\Str;

/** Append-only snapshots owned by a document. The document row serializes all history writes. */
class DocumentHistory
{
    /** Append the current document state. The caller must hold the document's write lock. */
    public function snapshot(Document $document, User $actor, ?string $description): void
    {
        $version = $document->versions()->make([
            'id' => Str::uuid()->toString(),
            'title' => $document->title,
            'content' => $document->content,
            'version_number' => 1 + (int) $document->versions()->max('version_number'),
            'change_description' => $description,
            'author_id' => $actor->id,
        ]);
        $version->forceFill(['content_format' => $document->content_format])->save();
    }
}
