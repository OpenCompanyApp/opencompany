<?php

namespace App\Domain\Work\Application\Lists;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Models\ListItem;
use App\Models\ListItemComment;
use App\Models\ListStatus;
use App\Models\ListTemplate;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Arr;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/**
 * Owns workspace list trees, item ordering and shared status definitions.
 * HTTP callers authorize the workspace before entering these transactions.
 */
final class ManageLists
{
    /**
     * Query people who can be assigned a workspace list item.
     *
     * @return Builder<User>
     */
    public function assignees(Workspace $workspace): Builder
    {
        return User::query()->where(function (Builder $query) use ($workspace): void {
            $query->where(fn (Builder $agents) => $agents->where('type', 'agent')->where('workspace_id', $workspace->id))
                ->orWhereIn('id', $workspace->members()->select('users.id')->getQuery());
        });
    }

    /**
     * Create against the selected project's current status and sibling order.
     *
     * @param  array<string, mixed>  $fields
     */
    public function createItem(Workspace $workspace, array $fields, ?string $creatorId, ?User $actor): ListItem
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $fields, $creatorId, $actor): ListItem {
            $folder = (bool) ($fields['is_folder'] ?? false);
            $parentId = $fields['parent_id'] ?? null;
            $this->assertItemReferences($workspace, $fields, $actor);

            $status = $folder ? $this->defaultStatus($workspace) : ($fields['status'] ?? $this->defaultStatus($workspace));
            $statusRecord = $this->statusBySlug($workspace, $status);
            $siblings = ListItem::forWorkspace($workspace)->where('parent_id', $parentId)->where('is_folder', $folder);
            if (! $folder) {
                $siblings->where('status', $status);
            }

            $item = ListItem::create([
                'id' => (string) Str::uuid(),
                'workspace_id' => $workspace->id,
                'parent_id' => $parentId,
                'is_folder' => $folder,
                'title' => $fields['title'],
                'description' => $fields['description'] ?? '',
                'status' => $status,
                'priority' => $folder ? 'medium' : ($fields['priority'] ?? 'medium'),
                'assignee_id' => $fields['assignee_id'] ?? null,
                'creator_id' => $creatorId,
                'channel_id' => $fields['channel_id'] ?? null,
                'due_date' => $fields['due_date'] ?? null,
                'position' => ($siblings->max('position') ?? 0) + 1,
                'completed_at' => ! $folder && $statusRecord?->is_done ? now() : null,
            ]);
            $this->writeCollaborators($item, $fields['collaborator_ids'] ?? []);

            return $item;
        });
    }

    /**
     * Apply an item patch and collaborator replacement as one operation.
     *
     * @param  array<string, mixed>  $fields
     */
    public function updateItem(Workspace $workspace, ListItem $item, array $fields, ?User $actor): ListItem
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $item, $fields, $actor): ListItem {
            $item = ListItem::forWorkspace($workspace)->findOrFail($item->id);
            if (array_key_exists('parent_id', $fields)) {
                $this->checkParent($workspace, $fields['parent_id'], $item->is_folder, $item->id);
            }
            $this->checkReferences($workspace, $fields, $actor);
            $this->applyItemFields($workspace, $item, Arr::except($fields, ['collaborator_ids']));

            if (array_key_exists('collaborator_ids', $fields)) {
                $item->collaboratorPivots()->delete();
                $this->writeCollaborators($item, $fields['collaborator_ids']);
            }

            return $item;
        });
    }

    /**
     * Persist drag-and-drop positions, including any completion transitions.
     *
     * @param  list<array{id: string, position: int, status?: string}>  $positions
     */
    public function reorderItems(Workspace $workspace, array $positions, bool $strict = true): void
    {
        $this->withWorkspaceLock($workspace, function () use ($workspace, $positions, $strict): void {
            foreach ($positions as $position) {
                $item = ListItem::forWorkspace($workspace)->find($position['id']);
                abort_if($strict && $item === null, 404);
                if ($item !== null) {
                    $this->applyItemFields($workspace, $item, Arr::only($position, ['position', 'status']));
                }
            }
        });
    }

    /** Trash a project and its live descendants as one restorable batch. */
    public function trashItem(Workspace $workspace, ListItem $item, ?string $actorId): void
    {
        $this->withWorkspaceLock($workspace, function () use ($workspace, $item, $actorId): void {
            ListItem::forWorkspace($workspace)->findOrFail($item->id)->trashAsBatch($actorId);
        });
    }

    /** Restore only this item's trash batch, and require its parent to be live. */
    public function restoreItem(Workspace $workspace, string $id): ListItem
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $id): ListItem {
            $item = ListItem::forWorkspace($workspace)->onlyTrashed()->findOrFail($id);
            $this->checkParent($workspace, $item->parent_id, $item->is_folder);
            $item->restore();

            return $item;
        });
    }

    /** Replies can only attach to a top-level comment of the same item. */
    public function comment(ListItem $item, string $authorId, string $content, ?string $parentId): ListItemComment
    {
        $this->assertCommentParent($item, $parentId);

        return $item->comments()->create([
            'id' => (string) Str::uuid(),
            'author_id' => $authorId,
            'content' => $content,
            'parent_id' => $parentId,
        ]);
    }

    /** Resolve an optional reply target before reading a comment creation receipt. */
    public function assertCommentParent(ListItem $item, ?string $parentId): void
    {
        if ($parentId !== null) {
            $item->comments()->whereNull('parent_id')->findOrFail($parentId);
        }
    }

    /**
     * Allocate a workspace-unique slug and position under the workspace lock.
     *
     * @param  array<string, mixed>  $fields
     */
    public function createStatus(Workspace $workspace, array $fields): ListStatus
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $fields): ListStatus {
            $statuses = ListStatus::forWorkspace($workspace);
            $base = substr(Str::slug($fields['name'], '_') ?: 'status', 0, 40);
            $slug = $base;
            for ($suffix = 1; (clone $statuses)->where('slug', $slug)->exists(); $suffix++) {
                $slug = $base.'_'.$suffix;
            }

            return ListStatus::create($fields + [
                'id' => (string) Str::uuid(),
                'workspace_id' => $workspace->id,
                'slug' => $slug,
                'position' => ($statuses->max('position') ?? -1) + 1,
                'is_done' => false,
                'is_default' => false,
            ]);
        });
    }

    /**
     * Maintain at most one default, even with concurrent requests.
     *
     * @param  array<string, mixed>  $fields
     */
    public function updateStatus(Workspace $workspace, ListStatus $status, array $fields): ListStatus
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $status, $fields): ListStatus {
            $statuses = ListStatus::forWorkspace($workspace);
            $status = (clone $statuses)->findOrFail($status->id);
            if ($fields['is_default'] ?? false) {
                (clone $statuses)->whereKeyNot($status->id)->where('is_default', true)->update(['is_default' => false]);
            }
            if (($fields['is_done'] ?? false) && ! $status->is_done
                && ! (clone $statuses)->whereKeyNot($status->id)->where('is_done', false)->exists()) {
                throw ValidationException::withMessages(['is_done' => 'Keep at least one open status.']);
            }
            if (array_key_exists('is_done', $fields) && (bool) $fields['is_done'] !== $status->is_done) {
                ListItem::forWorkspace($workspace)->withTrashed()->where('status', $status->slug)->where('is_folder', false)
                    ->update(['completed_at' => $fields['is_done'] ? now() : null]);
            }
            $status->update($fields);

            return $status;
        });
    }

    /**
     * Save status ordering atomically. Legacy clients may submit stale targets.
     *
     * @param  list<array{id: string, position: int}>  $positions
     */
    public function reorderStatuses(Workspace $workspace, array $positions, bool $strict = true): void
    {
        $this->withWorkspaceLock($workspace, function () use ($workspace, $positions, $strict): void {
            foreach ($positions as $position) {
                $status = ListStatus::forWorkspace($workspace)->find($position['id']);
                abort_if($strict && $status === null, 404);
                $status?->update(['position' => $position['position']]);
            }
        });
    }

    /** Move live and trashed items off a removed status before deleting it. */
    public function deleteStatus(Workspace $workspace, ListStatus $status, ?string $replacement): void
    {
        $this->withWorkspaceLock($workspace, function () use ($workspace, $status, $replacement): void {
            $statuses = ListStatus::forWorkspace($workspace);
            $status = (clone $statuses)->findOrFail($status->id);
            if ($status->is_default) {
                throw ValidationException::withMessages(['status' => 'Cannot delete the default status.']);
            }
            if (! $status->is_done && ! (clone $statuses)->whereKeyNot($status->id)->where('is_done', false)->exists()) {
                throw ValidationException::withMessages(['status' => 'Keep at least one open status.']);
            }
            $slug = $replacement ?? $this->defaultStatus($workspace);
            if ($slug === $status->slug) {
                throw ValidationException::withMessages(['replacement_status' => 'Choose a different status.']);
            }
            $target = $this->statusBySlug($workspace, $slug);
            $items = ListItem::forWorkspace($workspace)->withTrashed()->where('status', $status->slug);
            if ($target?->is_done) {
                (clone $items)->where('is_folder', false)->whereNull('completed_at')->update(['completed_at' => now()]);
                $items->update(['status' => $slug]);
            } else {
                $items->update(['status' => $slug, 'completed_at' => null]);
            }
            $status->delete();
        });
    }

    /**
     * Store a workspace template after verifying the default assignee.
     *
     * @param  array<string, mixed>  $fields
     */
    public function createTemplate(Workspace $workspace, array $fields, User $actor): ListTemplate
    {
        $this->checkReferences($workspace, $fields, $actor);

        return ListTemplate::create($fields + [
            'id' => (string) Str::uuid(),
            'workspace_id' => $workspace->id,
            'created_by_id' => $actor->id,
        ]);
    }

    /**
     * Validate the selected folder and participants before a receipt is read.
     *
     * @param  array<string, mixed>  $fields
     */
    public function assertItemReferences(Workspace $workspace, array $fields, ?User $actor): void
    {
        $this->checkParent($workspace, $fields['parent_id'] ?? null, (bool) ($fields['is_folder'] ?? false));
        $this->checkReferences($workspace, $fields, $actor);
    }

    /**
     * Update item defaults only after validating their workspace references.
     *
     * @param array<string, mixed> $fields
     */
    public function updateTemplate(Workspace $workspace, string $id, array $fields, User $actor): ListTemplate
    {
        $template = ListTemplate::forWorkspace($workspace)->findOrFail($id);
        $this->checkReferences($workspace, $fields, $actor);
        $template->update($fields);

        return $template;
    }

    /** Remove the template without affecting items already instantiated from it. */
    public function deleteTemplate(Workspace $workspace, string $id): void
    {
        ListTemplate::forWorkspace($workspace)->findOrFail($id)->delete();
    }

    /** @param array<string, mixed> $fields Submitted item overrides. */
    public function assertTemplateItemReferences(Workspace $workspace, ListTemplate $template, array $fields, User $actor): void
    {
        $this->assertItemReferences($workspace, $this->templateItemFields($template, $fields), $actor);
    }

    /**
     * Create an item with template defaults, recording the use in the same commit.
     *
     * @param  array<string, mixed>  $fields
     */
    public function instantiate(Workspace $workspace, ListTemplate $template, array $fields, User $actor): ListItem
    {
        return $this->withWorkspaceLock($workspace, function () use ($workspace, $template, $fields, $actor): ListItem {
            $template = ListTemplate::forWorkspace($workspace)->lockForUpdate()->findOrFail($template->id);
            $item = $this->createItem($workspace, $this->templateItemFields($template, $fields), (string) $actor->id, $actor);
            $item->setAttribute('estimated_cost', $fields['estimated_cost'] ?? $template->estimated_cost);
            $item->save();
            $template->increment('usage_count');

            return $item;
        });
    }

    /**
     * @param  array<string, mixed>  $fields
     * @return array<string, mixed>
     */
    private function templateItemFields(ListTemplate $template, array $fields): array
    {
        return $fields + [
            'title' => $template->default_title,
            'description' => $template->default_description,
            'priority' => $template->default_priority,
            'assignee_id' => $template->default_assignee_id,
        ];
    }

    /**
     * @param  array<string, mixed>  $fields
     */
    private function applyItemFields(Workspace $workspace, ListItem $item, array $fields): void
    {
        if (array_key_exists('description', $fields)) {
            $fields['description'] ??= '';
        }
        if (isset($fields['status'])) {
            $status = $this->statusBySlug($workspace, $fields['status']);
            $fields['completed_at'] = $status?->is_done ? ($item->completed_at ?? now()) : null;
        }
        $item->update($fields);
    }

    private function defaultStatus(Workspace $workspace): string
    {
        $statuses = ListStatus::forWorkspace($workspace);

        return (clone $statuses)->where('is_default', true)->value('slug')
            ?? $statuses->where('is_done', false)->orderBy('position')->orderBy('id')->value('slug')
            ?? 'backlog';
    }

    private function statusBySlug(Workspace $workspace, string $slug): ?ListStatus
    {
        $statuses = ListStatus::forWorkspace($workspace);
        $status = (clone $statuses)->where('slug', $slug)->first();
        if ($status === null && ($slug !== 'backlog' || $statuses->exists())) {
            throw ValidationException::withMessages(['status' => 'Choose a status in this workspace.']);
        }

        return $status;
    }

    /** Reject cycles before a move can affect tree traversal or trash cascades. */
    private function checkParent(Workspace $workspace, ?string $parentId, bool $folder, ?string $itemId = null): void
    {
        if ($parentId === null && ! $folder) {
            throw ValidationException::withMessages(['parent_id' => 'Items must belong to a project.']);
        }
        $seen = [];
        while ($parentId !== null) {
            if ($parentId === $itemId || isset($seen[$parentId])) {
                throw ValidationException::withMessages(['parent_id' => 'A project cannot contain itself.']);
            }
            $seen[$parentId] = true;
            $parentId = ListItem::forWorkspace($workspace)->where('is_folder', true)->findOrFail($parentId)->parent_id;
        }
    }

    /**
     * Foreign assignees and unreadable channels are indistinguishable from missing targets.
     *
     * @param  array<string, mixed>  $fields
     */
    public function checkReferences(Workspace $workspace, array $fields, ?User $actor): void
    {
        $users = array_unique(array_filter([
            $fields['assignee_id'] ?? null,
            $fields['default_assignee_id'] ?? null,
            ...($fields['collaborator_ids'] ?? []),
        ], static fn ($value) => $value !== null));
        if ($users !== []) {
            abort_unless($this->assignees($workspace)->whereKey($users)->count() === count($users), 404);
        }
        if ($actor !== null && isset($fields['channel_id'])) {
            app(AuthorizationScopes::class)->readableChannels($actor, $workspace)->findOrFail($fields['channel_id']);
        }
    }

    /**
     * @param  list<string>  $ids
     */
    private function writeCollaborators(ListItem $item, array $ids): void
    {
        foreach (array_unique($ids) as $id) {
            $item->collaboratorPivots()->create(['id' => (string) Str::uuid(), 'user_id' => $id]);
        }
    }

    /**
     * Serialize tree and status mutations so related invariants survive retries and concurrent edits.
     *
     * @template TResult
     *
     * @param  callable(): TResult  $operation
     * @return TResult
     */
    private function withWorkspaceLock(Workspace $workspace, callable $operation): mixed
    {
        return DB::transaction(function () use ($workspace, $operation) {
            Workspace::query()->lockForUpdate()->findOrFail($workspace->id);

            return $operation();
        });
    }
}
