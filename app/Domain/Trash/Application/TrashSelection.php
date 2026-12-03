<?php

namespace App\Domain\Trash\Application;

use App\Domain\Authorization\Application\AuthorizationFacts;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\WorkspaceFileTrash;
use App\Models\ApprovalRequest;
use App\Models\DataTable;
use App\Models\DataTableRow;
use App\Models\Document;
use App\Models\ListItem;
use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Str;

/**
 * An exact, locked selection of live workspace records. Owns scope checks
 * and the review binding. Model cascades and file trash own batch metadata.
 */
final class TrashSelection
{
    /**
     * @param  list<Document|ListItem|WorkspaceFile>  $descendants
     */
    private function __construct(
        public readonly TrashArea $area,
        public readonly DataTable|DataTableRow|Document|ListItem|Routine|WorkspaceFile $root,
        private readonly array $descendants,
        private readonly string $name,
        private readonly ?string $location,
    ) {}

    /** Caller holds the workspace transition lock. Scope the parent and row independently. */
    public static function lock(Workspace $workspace, TrashArea $area, string $id, ?string $tableId): self
    {
        if ($area === TrashArea::Tables || $area === TrashArea::TableRows) {
            abort_unless(Str::isUuid($id), 404);
        }

        $table = null;
        if ($area === TrashArea::TableRows) {
            abort_unless(is_string($tableId) && Str::isUuid($tableId), 404);
            $table = DataTable::forWorkspace($workspace)->lockForUpdate()->findOrFail($tableId);
        }

        $root = match ($area) {
            TrashArea::Documents => Document::forWorkspace($workspace)->lockForUpdate()->findOrFail($id),
            TrashArea::Files => WorkspaceFile::forWorkspace($workspace)->lockForUpdate()->findOrFail($id),
            TrashArea::Tables => DataTable::forWorkspace($workspace)->lockForUpdate()->findOrFail($id),
            TrashArea::TableRows => $table->rows()->lockForUpdate()->findOrFail($id),
            TrashArea::ListItems => ListItem::forWorkspace($workspace)->lockForUpdate()->findOrFail($id),
            TrashArea::Routines => Routine::forWorkspace($workspace)->lockForUpdate()->findOrFail($id),
        };

        if ($root instanceof Routine) {
            app(DefinitionTrash::class)->requireMutable($root);
        }

        $tree = match (true) {
            $root instanceof Document, $root instanceof ListItem => self::descendants($workspace, $root),
            $root instanceof WorkspaceFile => app(WorkspaceFileTrash::class)->liveTree($workspace, $root)->reject(fn (WorkspaceFile $file) => $file->is($root)),
            default => new Collection,
        };

        $name = match (true) {
            $root instanceof DataTableRow => 'Row '.$root->id,
            $root instanceof Document, $root instanceof ListItem => $root->title,
            default => $root->name,
        };
        $location = match (true) {
            $root instanceof Document => $root->parent_id === null ? null : Document::forWorkspace($workspace)->whereKey($root->parent_id)->value('title'),
            $root instanceof ListItem => $root->parent_id === null ? null : ListItem::forWorkspace($workspace)->whereKey($root->parent_id)->value('title'),
            $root instanceof WorkspaceFile => $root->parent_id === null ? null : WorkspaceFile::forWorkspace($workspace)->whereKey($root->parent_id)->value('name'),
            default => $table?->name,
        };

        return new self($area, $root, $tree->values()->all(), $name, $location);
    }

    /**
     * A proposal carries no more authority than its requester and principal.
     * Document sharing is checked on every affected record before review and
     * again before applying the batch.
     */
    public function authorizeDocuments(Workspace $workspace, User $actor, ?User $principal): void
    {
        if (! $this->root instanceof Document) {
            return;
        }

        $authorization = app(AuthorizationService::class);
        $documents = [$this->root, ...$this->descendants];
        $facts = app(AuthorizationFacts::class)->documents($workspace, $documents);
        foreach ($principal !== null && ! $principal->is($actor) ? [$actor, $principal] : [$actor] as $identity) {
            foreach ($facts as $document) {
                $authorization->authorize($identity, 'document.delete', $document, workspace: $workspace);
            }
        }
    }

    /**
     * Bind the reviewer to these records and their placement. A renamed or
     * moved root, or an added or replaced child, requires a fresh proposal.
     *
     * @return array{area: string, item_id: string, item_name: string, item_count: int, location: string|null, table_id: string|null, selection_hash: string, document_ids: list<string>}
     */
    public function context(?string $tableId): array
    {
        $children = [];
        foreach ($this->descendants as $child) {
            $children[(string) $child->getKey()] = $child->getAttribute('parent_id');
        }
        ksort($children);
        $id = (string) $this->root->getKey();

        return [
            'area' => $this->area->value,
            'item_id' => $id,
            'item_name' => $this->name,
            'item_count' => 1 + count($children),
            'location' => $this->location,
            'table_id' => $tableId,
            'selection_hash' => hash('sha256', json_encode([
                $this->area->value, $id, $tableId, $this->name, $this->location,
                $this->root->getAttribute('parent_id'), $this->root->getRawOriginal('updated_at'), $children,
            ], JSON_THROW_ON_ERROR)),
            'document_ids' => $this->root instanceof Document ? $this->itemIds() : [],
        ];
    }

    /** Apply inside the caller's approval transaction. A failure rolls back the decision and the trash move. */
    public function apply(Workspace $workspace, User $actor, ?User $principal, ?ApprovalRequest $approval = null): void
    {
        $root = $this->root;
        if ($root instanceof WorkspaceFile) {
            app(WorkspaceFileTrash::class)->trashLockedTree($workspace, $root, $this->itemIds(), $actor);
        } elseif ($root instanceof Document || $root instanceof ListItem) {
            $root->trashAsBatch((string) $actor->id);
        } else {
            $root->delete();
        }

        app(TrashPolicy::class)->record($actor, $workspace, 'delete', $this->area->subjectType(), $root, $approval, $principal);
    }

    /** @return list<string> All roots of overlapping proposals consumed by this move. */
    public function itemIds(): array
    {
        return [(string) $this->root->getKey(), ...array_map(fn (Model $child) => (string) $child->getKey(), $this->descendants)];
    }

    /** @template T of Document|ListItem
     * @param  T  $root
     * @return Collection<int, T>
     */
    private static function descendants(Workspace $workspace, Document|ListItem $root): Collection
    {
        $tree = new Collection;
        $seen = [$root->id];
        $frontier = $seen;
        while ($frontier !== []) {
            $children = $root->newQuery()->forWorkspace($workspace)->whereIn('parent_id', $frontier)
                ->whereKeyNot($seen)->orderBy('id')->lockForUpdate()->get();
            $frontier = $children->modelKeys();
            array_push($seen, ...$frontier);
            $tree = $tree->merge($children)->values();
        }

        return $tree;
    }
}
