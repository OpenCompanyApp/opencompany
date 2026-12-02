<?php

namespace App\Domain\Trash\Application;

use App\Models\ApprovalRequest;
use App\Models\DataTable;
use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/**
 * Trash lifecycle for workspace table and routine definitions. Soft deletion
 * hides the parent from its normal entry points and leaves all children
 * untouched. A restore returns the same IDs and previously trashed rows stay
 * in the row trash. Only purge removes dependent definition data.
 */
final class DefinitionTrash
{
    public function __construct(private TrashPolicy $policy) {}

    /**
     * @param  class-string<DataTable|Routine>  $model
     * @return Builder<DataTable>|Builder<Routine>
     */
    public function query(Workspace $workspace, string $model): Builder
    {
        return (new $model)->newQuery()->forWorkspace($workspace)->onlyTrashed();
    }

    /**
     * Apply one workspace-scoped transition and record the outcome atomically.
     *
     * @param  class-string<DataTable|Routine>  $model
     * @param  'delete'|'restore'  $operation
     */
    public function mutate(User $actor, Workspace $workspace, string $model, string $id, string $operation): void
    {
        abort_unless($model === DataTable::class ? Str::isUuid($id) : ($id !== '' && strlen($id) <= 255), 404);

        $query = $operation === 'delete' ? $model::forWorkspace($workspace) : $this->query($workspace, $model);
        $record = (clone $query)->findOrFail($id);
        $this->authorize($actor, $workspace, $record, $operation);

        DB::transaction(function () use ($actor, $workspace, $query, $id, $operation): void {
            $this->apply($actor, $workspace, $query->lockForUpdate()->findOrFail($id), $operation);
        });
    }

    /**
     * Trash a routine selection as a unit. Legacy callers keep best-effort
     * ID lookup. Built-in routines never enter the trash.
     *
     * @param  array<int, string>  $ids
     */
    public function deleteRoutines(User $actor, Workspace $workspace, array $ids, bool $strict): int
    {
        $query = Routine::forWorkspace($workspace)->whereIn('id', $ids)->orderBy('id');
        $selection = (clone $query)->get();
        abort_if($strict && $selection->count() !== count($ids), 404);

        $routines = $selection->reject(fn (Routine $routine) => $routine->isBuiltin());
        foreach ($routines as $routine) {
            $this->authorize($actor, $workspace, $routine, 'delete');
        }

        return DB::transaction(function () use ($actor, $workspace, $query, $routines, $strict): int {
            $locked = $query->whereKey($routines->modelKeys())->lockForUpdate()->get();
            abort_if($strict && $locked->count() !== $routines->count(), 404);

            foreach ($locked as $routine) {
                $this->apply($actor, $workspace, $routine, 'delete');
            }

            return $locked->count();
        });
    }

    /**
     * Recheck age and preset under the record lock. Restores and repeat sweeps
     * that won the lock first leave no work here.
     *
     * @param  class-string<DataTable|Routine>  $model
     */
    public function purgeExpired(Workspace $workspace, string $model, string $id): void
    {
        DB::transaction(function () use ($workspace, $model, $id): void {
            $workspace = Workspace::query()->lockForUpdate()->findOrFail($workspace->id);
            $record = $this->query($workspace, $model)
                ->where('deleted_at', '<=', now()->subDays(TrashPolicy::RETENTION_DAYS))
                ->lockForUpdate()->find($id);
            if ($record !== null && ! ($record instanceof Routine && $record->isBuiltin()) && $this->policy->allowsRetentionPurge($workspace)) {
                $this->finishPurge($workspace, $record, null);
            }
        });
    }

    /** Built-in definitions are protected even when the caller can edit the workspace. */
    private function authorize(User $actor, Workspace $workspace, DataTable|Routine $record, string $operation): void
    {
        $this->requireMutable($record);

        $this->policy->authorize($actor, $workspace, $operation, $record instanceof Routine ? 'routine' : 'table', $record);
    }

    /**
     * Apply an authorized, reversible transition to a locked definition.
     *
     * @param  'delete'|'restore'  $operation
     */
    private function apply(User $actor, Workspace $workspace, DataTable|Routine $record, string $operation): void
    {
        match ($operation) {
            'delete' => $record->delete(),
            'restore' => $this->restore($record),
        };

        $this->policy->record($actor, $workspace, $operation, $record instanceof Routine ? 'routine' : 'table', $record);
    }

    /** Restart scheduling from the current time without replaying missed ticks. */
    private function restore(DataTable|Routine $record): void
    {
        $record->forceFill(['purge_approval_id' => null])->restore();
        if ($record instanceof Routine) {
            $record->refreshNextRunAt();
        }
    }

    /** Built-in definitions cannot enter the trash or be purged from legacy trash rows. */
    public function requireMutable(DataTable|Routine $record): void
    {
        if ($record instanceof Routine && $record->isBuiltin()) {
            throw ValidationException::withMessages(['routine' => 'Built-in routines are managed by OpenCompany and cannot be deleted.']);
        }
    }

    /**
     * Purge a locked definition and commit its audit outcome with the deletion.
     * Task history is owned separately by Work.
     */
    public function finishPurge(Workspace $workspace, DataTable|Routine $record, ?User $actor, ?ApprovalRequest $approval = null, ?User $principal = null): void
    {
        if ($record instanceof Routine) {
            DB::table('routine_script_revisions')->where('workspace_id', $record->workspace_id)
                ->where('routine_id', $record->id)->delete();
        }
        $record->forceDelete();
        $this->policy->record($actor, $workspace, 'purge', $record instanceof Routine ? 'routine' : 'table', $record, $approval, $principal);
    }
}
