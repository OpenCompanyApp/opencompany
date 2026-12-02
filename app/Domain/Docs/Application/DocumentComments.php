<?php

namespace App\Domain\Docs\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Document;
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

    /** @return HasMany<DocumentComment, Document> */
    public function query(User $actor, string $id): HasMany
    {
        return $this->documents->authorized($actor, $id)->comments()->with(['author', 'resolvedBy']);
    }

    /** Authorize commenting and require a parent in the same document before replay. */
    public function resolveCreateReferences(User $actor, string $id, ?string $parentId): Document
    {
        $document = $this->documents->authorized($actor, $id, 'document.comment');
        if ($parentId !== null) {
            $document->comments()->findOrFail($parentId);
        }

        return $document;
    }

    /** Resolve the reply target through the same document before persisting a comment. */
    public function create(User $actor, string $id, string $content, ?string $parentId): DocumentComment
    {
        $document = $this->resolveCreateReferences($actor, $id, $parentId);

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
