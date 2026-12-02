<?php

namespace App\Domain\Files\Application;

use App\Domain\Trash\Application\TrashPolicy;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use App\Services\AgentPermissionService;
use App\Services\FileSystemService;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use RuntimeException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * File trash shared by HTTP, direct file tools and the VFS. Trash and restore
 * change metadata only. Each restore or purge operates on exactly one batch,
 * so independently trashed descendants keep their own retention window.
 */
final class WorkspaceFileTrash
{
    public function __construct(
        private TrashPolicy $policy,
        private FileSystemService $storage,
        private AgentPermissionService $permissions,
    ) {}

    /** @return Builder<WorkspaceFile> Batch roots only, including legacy single-item trash. */
    public function query(Workspace $workspace): Builder
    {
        return WorkspaceFile::forWorkspace($workspace)->onlyTrashed()
            ->where(fn (Builder $roots) => $roots->whereNotNull('metadata->trash->original_name')->orWhereNull('trash_batch_id'));
    }

    /**
     * Move the current live subtree to one trash batch. The caller's tool
     * gate, if any, runs first. Folder scope is rechecked on locked records.
     */
    public function delete(User $actor, Workspace $workspace, string $id, bool $recursive = true): int
    {
        $file = WorkspaceFile::forWorkspace($workspace)->findOrFail($id);
        $this->policy->authorize($actor, $workspace, 'delete', 'file', $file);

        return DB::transaction(function () use ($actor, $workspace, $id, $recursive): int {
            $this->lockWorkspace($workspace);
            $root = WorkspaceFile::forWorkspace($workspace)->lockForUpdate()->findOrFail($id);
            $tree = $this->tree($workspace, $root, live: true);
            abort_if(! $recursive && $tree->count() > 1, 409, 'Set recursive=true to move a non-empty folder to trash.');
            if ($actor->type === 'agent') {
                foreach ($tree as $file) {
                    abort_unless($this->permissions->canAccessFilePath($actor, $file), 403);
                }
            }

            // Preserve the original slot for restore. The suffix frees names on
            // installations whose sibling uniqueness index includes trash rows.
            $metadata = $root->metadata ?? [];
            $metadata['trash'] = ['original_name' => $root->name, 'original_parent_id' => $root->parent_id];
            $suffix = '.trashed-'.substr($root->id, -8);
            WorkspaceFile::forWorkspace($workspace)->whereKey($id)->toBase()->update([
                'name' => Str::substr($root->name, 0, 255 - strlen($suffix)).$suffix,
                'metadata' => json_encode($metadata, JSON_THROW_ON_ERROR),
            ]);
            WorkspaceFile::forWorkspace($workspace)->whereKey($tree->modelKeys())->toBase()->update([
                'deleted_at' => now(),
                'deleted_by' => $actor->id,
                'trash_batch_id' => (string) Str::uuid(),
            ]);
            $this->policy->record($actor, $workspace, 'delete', 'file', $root);

            return $tree->count();
        });
    }

    /**
     * Restore to the original location, or a destination already resolved by
     * the VFS adapter. A missing original parent was purged, so use the root.
     *
     * @param  array{parent_id: string|null, name: string}|null  $destination
     */
    public function restore(User $actor, Workspace $workspace, string $id, ?array $destination = null): WorkspaceFile
    {
        $this->policy->authorize($actor, $workspace, 'restore', 'file', $this->query($workspace)->findOrFail($id));

        try {
            return DB::transaction(function () use ($actor, $workspace, $id, $destination): WorkspaceFile {
                $this->lockWorkspace($workspace);
                $root = $this->query($workspace)->lockForUpdate()->findOrFail($id);
                abort_if($root->purge_started_at !== null, 409, 'Permanent removal has started for this entry.');
                $metadata = $root->metadata ?? [];
                $name = $destination['name'] ?? $metadata['trash']['original_name'] ?? $root->name;
                $parentId = $destination === null
                    ? ($metadata['trash']['original_parent_id'] ?? $root->parent_id)
                    : $destination['parent_id'];
                $parent = WorkspaceFile::forWorkspace($workspace)->withTrashed()->where('is_folder', true)->find($parentId);
                abort_if($parent?->trashed() || ($parent === null && $parentId !== null && $destination !== null), 409, 'The destination folder is unavailable.');
                $parentId = $parent?->id;

                $collision = WorkspaceFile::forWorkspace($workspace)->where('parent_id', $parentId)->where('name', $name)->exists();
                abort_if($collision, 409, 'An item with that name already exists in this folder.');

                $tree = $this->tree($workspace, $root, live: false);
                WorkspaceFile::forWorkspace($workspace)->onlyTrashed()->whereKey($tree->modelKeys())->toBase()->update([
                    'deleted_at' => null,
                    'deleted_by' => null,
                    'trash_batch_id' => null,
                ]);
                unset($metadata['trash']);
                $restored = WorkspaceFile::forWorkspace($workspace)->findOrFail($id);
                $restored->forceFill(['parent_id' => $parentId, 'name' => $name, 'metadata' => $metadata ?: null])->save();
                $this->policy->record($actor, $workspace, 'restore', 'file', $restored);

                return $restored;
            });
        } catch (UniqueConstraintViolationException $error) {
            throw new ConflictHttpException('An item with that name already exists in this folder.', $error);
        }
    }

    /** Authorize even on retry. Only a trash root can start permanent removal. */
    public function purge(User $actor, Workspace $workspace, string $id): void
    {
        $root = $this->query($workspace)->findOrFail($id);
        $this->policy->authorize($actor, $workspace, 'purge', 'file', $root);
        $this->purgeBatch($actor, $workspace, $id);
    }

    /** Trusted retention path, with the same preset and a locked age check. */
    public function purgeExpired(Workspace $workspace, string $id): void
    {
        $this->purgeBatch(null, $workspace, $id);
    }

    /**
     * Commit a non-restorable marker before removing bytes. If a disk operation
     * fails, the trash root still exists and purge can retry idempotently.
     */
    private function purgeBatch(?User $actor, Workspace $workspace, string $id): void
    {
        $claimed = DB::transaction(function () use ($actor, $workspace, $id): bool {
            $this->lockWorkspace($workspace);
            $root = $this->query($workspace)->lockForUpdate()->find($id);
            if ($actor === null) {
                if ($root === null
                    || $root->deleted_at?->gt(now()->subDays(TrashPolicy::RETENTION_DAYS))
                    || ! $this->policy->allowsRetentionPurge($workspace->refresh())) {
                    return false;
                }
            }
            abort_if($root === null, 404);

            // Never cascade into an independently trashed item or a live item.
            $tree = $this->tree($workspace, $root, live: false);
            $this->detachIndependentEntries($workspace, $tree);
            $root->forceFill(['purge_started_at' => $root->purge_started_at ?? now()])->save();

            return true;
        });

        if (! $claimed) {
            return;
        }

        DB::transaction(function () use ($actor, $workspace, $id): void {
            $this->lockWorkspace($workspace);
            $root = $this->query($workspace)->lockForUpdate()->find($id);
            if ($root === null) {
                return; // A concurrent retry completed the same purge.
            }

            $tree = $this->tree($workspace, $root, live: false);
            $this->detachIndependentEntries($workspace, $tree);
            foreach ($tree as $file) {
                if ($file->is_folder || ! $file->storage_path) {
                    continue;
                }

                $disk = $this->storage->getDiskForFile($file);
                if (! $disk->delete($file->storage_path)) {
                    throw new RuntimeException('The storage disk could not purge a file.');
                }
            }

            $root->forceDelete();
            $this->policy->record($actor, $workspace, 'purge', 'file', $root);
        });
    }

    /**
     * Detach child trash roots before the parent FK cascades. Their original
     * parent reference stays in metadata, preserving existing VFS visibility.
     *
     * @param  Collection<int, WorkspaceFile>  $tree
     */
    private function detachIndependentEntries(Workspace $workspace, Collection $tree): void
    {
        $outside = WorkspaceFile::withTrashed()->whereIn('parent_id', $tree->modelKeys())->whereKeyNot($tree->modelKeys());
        abort_if((clone $outside)->where(fn (Builder $q) => $q->where('workspace_id', '!=', $workspace->id)->orWhereNull('deleted_at'))->exists(),
            409, 'The folder contains entries outside its trash batch.');
        $outside->forWorkspace($workspace)->toBase()->update(['parent_id' => null]);
    }

    /**
     * Walk only workspace descendants. Restore and purge follow batch
     * membership, whereas delete follows only currently live children.
     *
     * @return Collection<int, WorkspaceFile>
     */
    private function tree(Workspace $workspace, WorkspaceFile $root, bool $live): Collection
    {
        $tree = new Collection([$root]);
        $frontier = [$root->id];
        $batch = $root->getAttribute('trash_batch_id');
        while ($frontier !== [] && ($live || $batch !== null)) {
            $children = WorkspaceFile::forWorkspace($workspace)->whereIn('parent_id', $frontier)
                ->whereKeyNot($tree->modelKeys())
                ->when(! $live, fn (Builder $query) => $query->onlyTrashed()->where('trash_batch_id', $batch))
                ->lockForUpdate()->get();
            $frontier = $children->modelKeys();
            $tree = $tree->merge($children)->values();
        }

        return $tree;
    }

    /** Serialize trash transitions with the existing HTTP hierarchy lock. */
    private function lockWorkspace(Workspace $workspace): void
    {
        Workspace::query()->lockForUpdate()->findOrFail($workspace->id);
    }
}
