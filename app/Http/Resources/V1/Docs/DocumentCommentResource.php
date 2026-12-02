<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\DocumentComment;
use Illuminate\Http\Request;

/** Flat comment node. Clients use parent_id to assemble the thread. */
class DocumentCommentResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DocumentComment $comment */
        $comment = $this->resource;

        return [
            'id' => (string) $comment->id,
            'document_id' => (string) $comment->document_id,
            'parent_id' => $comment->parent_id === null ? null : (string) $comment->parent_id,
            'content' => $comment->content,
            'author' => $comment->author === null ? null : new ActorResource($comment->author),
            'resolved' => $comment->resolved,
            'resolved_by' => $comment->resolvedBy === null ? null : new ActorResource($comment->resolvedBy),
            'resolved_at' => self::timestamp($comment->resolved_at),
            'created_at' => self::timestamp($comment->created_at),
            'updated_at' => self::timestamp($comment->updated_at),
        ];
    }
}
