<?php

namespace App\Domain\Docs\Application;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Authorization\Application\AuthorizationFacts;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Document;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use App\Services\Memory\DocumentIndexingService;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/**
 * Workspace documents and sharing, used by both HTTP contracts.
 * The authorization engine decides access before any content is returned or mutated.
 */
class Documents
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationFacts $facts,
        private readonly DocumentHistory $history,
    ) {}

    /** @return Builder<Document> */
    public function query(bool $trashed = false): Builder
    {
        $query = Document::forWorkspace();

        return $trashed ? $query->onlyTrashed() : $query;
    }

    /**
     * Authorize lightweight tree records before paginating. Otherwise filtering
     * an already paginated page hides rows but leaks their position in cursors.
     *
     * @return Builder<Document>
     */
    public function visibleQuery(User $actor, bool $trashed, ?string $parentId): Builder
    {
        if ($parentId !== null) {
            // A trashed child can still belong to a live folder. Both parent
            // states remain subject to the same inherited sharing decision.
            $parent = Document::forWorkspace()->when($trashed, fn (Builder $query) => $query->withTrashed())->findOrFail($parentId);
            $this->authorization->authorize($actor, 'document.read', $parent);
        }

        $query = $this->query($trashed)->when($parentId !== null, fn (Builder $query) => $query->where('parent_id', $parentId));
        $ids = $this->readable($actor, $query->get(['id', 'workspace_id', 'author_id', 'parent_id', 'is_system', 'is_folder']))->modelKeys();

        return $query->whereKey($ids);
    }

    /** Resolve an ID inside the current workspace and conceal unreadable documents. */
    public function authorized(User $actor, string $id, string $action = 'document.read', bool $trashed = false, bool $lock = false): Document
    {
        $document = $this->query($trashed)->when($lock, fn (Builder $query) => $query->lockForUpdate())->findOrFail($id);
        $this->authorization->authorize($actor, 'document.read', $document);
        if ($action !== 'document.read') {
            $this->authorization->authorize($actor, $action, $document);
        }

        return $document;
    }

    /**
     * Return readable literal matches first, then supplement them from the workspace
     * index. Index lag or an unrelated semantic hit must not hide a text match.
     *
     * @return Collection<int, Document>
     */
    public function search(User $actor, string $query): Collection
    {
        if (strlen($query) < 2) {
            return new Collection;
        }

        try {
            $indexer = app(DocumentIndexingService::class);

            // Search all workspace document chunks, including identity/memory
            // collections, but do not scope by one agent for the general docs UI.
            $chunks = $indexer->search(
                query: $query,
                collection: null,
                agentId: null,
                limit: 20,
                minSimilarity: 0.3,
                scopeByAgent: false,
            );
        } catch (\Throwable) {
            // If embeddings or pgvector are unavailable, fall back to simple
            // database search so the docs UI remains functional.
            $chunks = collect();
        }

        // Over-fetch before policy filtering so hidden text hits do not
        // occupy the slots reserved for readable literal matches.
        $matches = Document::forWorkspace()
            ->where('is_folder', false)
            ->where(function ($q) use ($query) {
                $q->whereLike('title', '%'.$query.'%')
                    ->orWhereLike('content', '%'.$query.'%');
            })
            ->orderByDesc('updated_at')->orderBy('id')
            ->limit(50)
            ->get();
        $literal = $this->readable($actor, $matches)->take(10)->values();
        if ($chunks->isEmpty()) {
            return $literal;
        }

        $docScores = $chunks->groupBy('document_id')
            ->map(fn ($group) => $group->max('similarity'));

        $documents = $this->readable($actor, Document::forWorkspace()
            ->whereIn('id', $docScores->keys())
            ->where('is_folder', false)
            ->get())
            ->sort(fn (Document $left, Document $right): int => ($docScores->get($right->id, 0) <=> $docScores->get($left->id, 0)) ?: strcmp($left->id, $right->id))
            ->values();

        $documents->each(fn (Document $doc) => $doc->setAttribute('relevance', (int) round($docScores->get($doc->id, 0) * 100)));

        // Eloquent merges by document ID, retaining literal order for overlaps.
        return $literal->merge($documents)->take(20)->values();
    }

    /**
     * Create a document and its optional sharing rows atomically. Share IDs must
     * belong to this workspace. An editor grant takes precedence over a viewer grant.
     *
     * @param  array<string, mixed>  $data
     */
    public function create(User $actor, array $data): Document
    {
        return $this->mutate(function () use ($actor, $data): Document {
            [$parent, $shares] = $this->resolveCreateReferences($actor, $data, lock: true);

            $document = Document::create([
                'id' => Str::uuid()->toString(),
                'workspace_id' => workspace()->id,
                'title' => $data['title'],
                'content' => (string) ($data['content'] ?? ''),
                'content_format' => $data['content_format'] ?? 'markdown',
                'author_id' => $actor->id,
                'parent_id' => $parent?->id,
                'is_folder' => $data['is_folder'] ?? false,
                'color' => $data['color'] ?? null,
                'icon' => $data['icon'] ?? null,
            ]);

            foreach ($shares as $userId => $role) {
                $document->permissions()->create(['id' => Str::uuid()->toString(), 'user_id' => $userId, 'role' => $role]);
            }

            return $document->refresh();
        });
    }

    /**
     * Check the destination policy and all proposed share recipients before a
     * receipt can return a document created under these references.
     *
     * @param  array<string, mixed>  $data
     * @return array{?Document, array<string, string>}
     */
    public function resolveCreateReferences(User $actor, array $data, bool $lock = false): array
    {
        $parent = $this->destination($actor, $data['parent_id'] ?? null, $lock);
        $shares = array_replace(
            array_fill_keys($data['viewer_ids'] ?? [], 'viewer'),
            array_fill_keys($data['editor_ids'] ?? [], 'editor'),
        );
        if ($this->outsideWorkspace(array_keys($shares)) !== []) {
            throw (new ModelNotFoundException)->setModel(User::class);
        }

        return [$parent, $shares];
    }

    /**
     * Resolve the live document and proposed destination before checking a
     * snapshot receipt. Its old ETag may still match the recorded intent.
     *
     * @param  array<string, mixed>  $data
     */
    public function assertUpdateReferences(User $actor, string $id, array $data): void
    {
        $document = $this->authorized($actor, $id, 'document.write');
        if (array_key_exists('parent_id', $data) && $data['parent_id'] !== $document->parent_id) {
            $this->destination($actor, $data['parent_id'], lock: false);
        }
    }

    /**
     * Check the same revision token as VFS under the document row lock.
     * An optional snapshot captures the previous state in the same transaction.
     *
     * @param  array<string, mixed>  $data
     *
     * @throws DocumentVersionMismatch
     */
    public function update(User $actor, string $id, array $data, ?string $baseVersion): Document
    {
        return $this->mutate(function () use ($actor, $id, $data, $baseVersion): Document {
            if (array_key_exists('parent_id', $data)) {
                // Serialize parent changes across concurrent HTTP requests.
                Workspace::whereKey(workspace()->id)->lockForUpdate()->firstOrFail();
            }
            $document = $this->authorized($actor, $id, 'document.write', lock: true);
            if (array_key_exists('parent_id', $data) && $data['parent_id'] !== $document->parent_id) {
                $parent = $data['parent_id'] === null ? null : $this->authorized($actor, $data['parent_id'], lock: true);
                if ($parent !== null && $this->wouldCreateCycle($document, $parent)) {
                    throw ValidationException::withMessages(['parent_id' => 'A document cannot be moved inside itself.']);
                }
                $this->authorization->authorize($actor, 'document.create', $parent ?? workspace());
            }

            $changesContent = array_key_exists('content', $data) || array_key_exists('content_format', $data);
            if ($changesContent || ($baseVersion !== null && $baseVersion !== '')) {
                $this->checkVersion($document, $baseVersion);
            }
            if (($data['save_version'] ?? false) && $document->content !== '') {
                $this->history->snapshot($document, $actor, $data['change_description'] ?? null);
            }

            if (array_key_exists('content', $data)) {
                $data['content'] = (string) $data['content'];
            }
            $document->update(array_intersect_key($data, array_flip(['title', 'content', 'content_format', 'parent_id', 'color', 'icon'])));

            return $document;
        });
    }

    /**
     * Trash the selected document and its live subtree as a single batch.
     * Authorize every affected descendant before the model cascade runs.
     */
    public function trash(User $actor, string $id): void
    {
        $this->mutate(function () use ($actor, $id): void {
            Workspace::whereKey(workspace()->id)->lockForUpdate()->firstOrFail();
            $document = $this->authorized($actor, $id, 'document.delete', lock: true);
            $this->authorizeSubtree($actor, $document, 'document.delete');
            $document->trashAsBatch((string) $actor->id);
        });
    }

    /** Restore the original batch in place, after checking its parent and sharing rules. */
    public function restore(User $actor, string $id): Document
    {
        return $this->mutate(function () use ($actor, $id): Document {
            Workspace::whereKey(workspace()->id)->lockForUpdate()->firstOrFail();
            $document = $this->authorized($actor, $id, 'document.write', trashed: true, lock: true);
            $this->destination($actor, $document->parent_id);
            $this->authorizeSubtree($actor, $document, 'document.write', restoring: true);
            $document->restore();

            return $document;
        });
    }

    /**
     * Snapshot the replaced state and restore the target content and format in
     * one transaction. Legacy restores did not require a precondition.
     */
    public function restoreVersion(User $actor, string $id, string $versionId, ?string $baseVersion = null, bool $guardVersion = false): Document
    {
        return $this->mutate(function () use ($actor, $id, $versionId, $baseVersion, $guardVersion): Document {
            $document = $this->authorized($actor, $id, 'document.write', lock: true);
            $version = $document->versions()->findOrFail($versionId);
            if ($guardVersion) {
                $this->checkVersion($document, $baseVersion);
            }
            $this->history->snapshot($document, $actor, 'Auto-saved before restoring version '.$version->version_number);
            $document->update(['content' => $version->content, 'content_format' => $version->content_format]);

            return $document;
        });
    }

    /** Compare a token after the caller has locked and authorized the row. */
    private function checkVersion(Document $document, ?string $version): void
    {
        if ($version === null || $version === '' || ! hash_equals($document->contentVersion(), $version)) {
            throw new DocumentVersionMismatch($document, $version === null || $version === '');
        }
    }

    /**
     * Keep row locks through the decision and the write. A policy exception
     * only occurs before any data mutation, so commit its audit entry before
     * surfacing the denial to either HTTP contract. Other failures roll back.
     *
     * @template TResult
     *
     * @param  callable(): TResult  $operation
     * @return TResult
     */
    private function mutate(callable $operation): mixed
    {
        $result = DB::transaction(function () use ($operation) {
            try {
                return $operation();
            } catch (AuthorizationDenied $denial) {
                return $denial;
            }
        }, attempts: 3);

        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }

        return $result;
    }

    private function destination(User $actor, ?string $id, bool $lock = true): ?Document
    {
        $parent = $id === null ? null : $this->authorized($actor, $id, lock: $lock);
        $this->authorization->authorize($actor, 'document.create', $parent ?? workspace());

        return $parent;
    }

    private function wouldCreateCycle(Document $document, Document $parent): bool
    {
        $seen = [];
        while ($parent !== null) {
            if ($parent->id === $document->id || isset($seen[$parent->id])) {
                return true;
            }
            $seen[$parent->id] = true;
            $parent = $parent->parent_id === null ? null : Document::forWorkspace()->withTrashed()->find($parent->parent_id);
        }

        return false;
    }

    /**
     * Load the affected descendants through workspace-scoped queries. A denial
     * is deliberately generic because the actor may not read the blocking row.
     */
    private function authorizeSubtree(User $actor, Document $document, string $action, bool $restoring = false): void
    {
        if ($restoring && $document->trash_batch_id === null) {
            return;
        }

        $descendants = [];
        $frontier = [$document->id];
        $seen = [$document->id => true];
        while ($frontier !== []) {
            $children = $this->query($restoring)->whereIn('parent_id', $frontier)
                ->when($restoring, fn (Builder $query) => $query->where('trash_batch_id', $document->trash_batch_id))
                ->lockForUpdate()->get(['id', 'workspace_id', 'author_id', 'parent_id', 'is_system', 'is_folder']);
            $frontier = [];
            foreach ($children as $child) {
                if (! isset($seen[$child->id])) {
                    $seen[$child->id] = true;
                    $descendants[] = $child;
                    $frontier[] = $child->id;
                }
            }
        }

        if ($descendants !== []) {
            $decisions = $this->authorization->decideMany($actor, $action, $this->facts->documents(workspace(), $descendants), workspace());
            foreach ($descendants as $child) {
                if (! ($decisions[$child->id] ?? null)?->allowed()) {
                    // The single-resource decision records the denial and
                    // supplies the same concealment as a direct request.
                    $this->authorization->authorize($actor, $action, $child);
                }
            }
        }
    }

    /**
     * The documents the actor may read, in their original order. One facts
     * load for the whole list (two queries), then the engine per document.
     *
     * @param  iterable<Document>  $documents
     * @return Collection<int, Document>
     */
    public function readable(User $actor, iterable $documents): Collection
    {
        $documents = new Collection(collect($documents)->all());
        if ($documents->isEmpty()) {
            return $documents;
        }
        $facts = $this->facts->documents(workspace(), $documents);
        $decisions = $this->authorization->decideMany($actor, 'document.read', $facts, workspace());

        return new Collection($documents->filter(fn (Document $document): bool => ($decisions[(string) $document->id] ?? null)?->allowed() === true)->values()->all());
    }

    /**
     * Ids in $userIds that are neither members nor agents of this workspace.
     *
     * @param  array<mixed>  $userIds
     * @return list<string>
     */
    private function outsideWorkspace(array $userIds): array
    {
        $userIds = array_values(array_unique(array_map('strval', $userIds)));
        if ($userIds === []) {
            return [];
        }
        $inside = WorkspaceMember::query()->where('workspace_id', workspace()->id)->whereIn('user_id', $userIds)->pluck('user_id')
            ->merge(User::query()->where('type', 'agent')->where('workspace_id', workspace()->id)->whereIn('id', $userIds)->pluck('id'))
            ->map(fn ($id) => (string) $id)->all();

        return array_values(array_diff($userIds, $inside));
    }
}
