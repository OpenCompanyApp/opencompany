<?php

namespace App\Domain\Docs\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\DocumentComment;
use App\Models\User;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Support\Str;

/** Comment threads on an authorized workspace document. */
class DocumentComments
{
    public function __construct(
        private readonly Documents $documents,
        private readonly AuthorizationService $authorization,
    ) {}

    /** @return HasMany<DocumentComment, \App\Models\Document> */
    public function query(User $actor, string $id): HasMany
    {
        return $this->documents->authorized($actor, $id)->comments()->with(['author', 'resolvedBy']);
    }

    /** Resolve the reply target through the same document before persisting a comment. */
    public function create(User $actor, string $id, string $content, ?string $parentId, bool $legacy = false): DocumentComment
    {
        $document = $this->documents->authorized($actor, $id, 'document.comment');
        if ($parentId !== null && ! $document->comments()->whereKey($parentId)->exists()) {
            abort($legacy ? 422 : 404, 'The comment replied to is not on this document.');
        }

        return $document->comments()->create([
            'id' => Str::uuid()->toString(),
            'author_id' => $actor->id,
            'content' => $content,
            'parent_id' => $parentId,
        ])->refresh()->load(['author', 'resolvedBy']);
    }

    /** @param array<string, mixed> $data */
    public function update(User $actor, string $id, string $commentId, array $data): DocumentComment
    {
        $comment = $this->managed($actor, $id, $commentId);
        if (array_key_exists('resolved', $data)) {
            $data['resolved_at'] = $data['resolved'] ? now() : null;
            $data['resolved_by_id'] = $data['resolved'] ? $actor->id : null;
        }
        $comment->update($data);

        return $comment->load(['author', 'resolvedBy']);
    }

    public function delete(User $actor, string $id, string $commentId): void
    {
        $this->managed($actor, $id, $commentId)->delete();
    }

    private function managed(User $actor, string $id, string $commentId): DocumentComment
    {
        $comment = $this->query($actor, $id)->findOrFail($commentId);
        $this->authorization->authorize($actor, 'document.comment.manage', $comment);

        return $comment;
    }
}
