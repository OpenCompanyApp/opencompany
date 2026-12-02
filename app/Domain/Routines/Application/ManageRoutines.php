<?php

namespace App\Domain\Routines\Application;

use App\Domain\Routines\Domain\RoutineSchedule;
use App\Domain\Trash\Application\DefinitionTrash;
use App\Jobs\DispatchWithMutation;
use App\Jobs\RunBuiltinRoutineJob;
use App\Jobs\RunRoutineJob;
use App\Models\Routine;
use App\Models\Task;
use App\Models\User;
use App\Services\ScriptAdmission;
use Carbon\Carbon;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Query\Builder as QueryBuilder;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use RuntimeException;

/**
 * Workspace routine management use cases (API and UI).
 *
 * Owns schedule/field validation, CRUD, manual dispatch, run history, and
 * schedule previews. Execution stays in the queued routine runtime so web
 * requests never run user routines inline.
 *
 * Input uses the API's camelCase keys: `kind` (`agent` | `script`),
 * `instructions`, `script`, `mode`, `notify`, `cronExpression`, `timezone`,
 * `agentId`, `channelId`, `keepHistory`, `isActive`.
 *
 * Invariants:
 *  - every query is scoped with `forWorkspace()`;
 *  - Ruby source is admitted (validated with the pinned engine) before it is
 *    stored, so a syntax failure never becomes a scheduled incident;
 *  - built-in routines are system-managed: they cannot be created, edited or
 *    deleted here (BuiltinRoutineRegistry owns their rows);
 *  - a manual run is a human action and starts its own causality chain.
 */
class ManageRoutines
{
    /** @return Collection<int, Routine> */
    public function list(): Collection
    {
        return $this->routineQuery()->orderBy('name')->get();
    }

    /**
     * @param  array<string, mixed>  $data
     *
     * @throws ValidationException when the Ruby source is not admitted
     */
    public function create(array $data): Routine
    {
        $kind = $data['kind'] ?? Routine::KIND_AGENT;
        $this->assertUserKind($kind);
        $admission = $kind === Routine::KIND_SCRIPT
            ? app(ScriptAdmission::class)->admit((string) ($data['script'] ?? '')) : [];

        return Routine::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => workspace()->id,
            'name' => $data['name'],
            'description' => $data['description'] ?? null,
            'kind' => $kind,
            'agent_id' => $data['agentId'],
            'instructions' => $kind === Routine::KIND_AGENT ? ($data['instructions'] ?? null) : null,
            'script' => $kind === Routine::KIND_SCRIPT ? ($data['script'] ?? null) : null,
            ...$admission,
            'mode' => $data['mode'] ?? Routine::MODE_ACT,
            'notify' => $data['notify'] ?? Routine::NOTIFY_ALWAYS,
            'cron_expression' => $data['cronExpression'],
            'timezone' => $data['timezone'] ?? 'UTC',
            'channel_id' => $data['channelId'] ?? null,
            'keep_history' => $this->booleanValue($data['keepHistory'] ?? true),
            'created_by_id' => $data['createdById'],
            'is_active' => true,
        ])->load(['agent', 'channel', 'createdBy']);
    }

    public function show(string $id): Routine
    {
        return $this->routineQuery()->findOrFail($id);
    }

    /**
     * @param  array<string, mixed>  $input
     *
     * @throws ValidationException for built-ins, unknown kinds, or unadmitted Ruby
     */
    public function update(string $id, array $input): Routine
    {
        $routine = Routine::forWorkspace()->findOrFail($id);
        $this->assertEditable($routine);
        $data = [];

        foreach (['name', 'description', 'instructions', 'script', 'timezone', 'mode', 'notify'] as $field) {
            if (array_key_exists($field, $input)) {
                $data[$field] = $input[$field];
            }
        }

        foreach (['agentId' => 'agent_id', 'channelId' => 'channel_id', 'cronExpression' => 'cron_expression'] as $inputKey => $column) {
            if (array_key_exists($inputKey, $input)) {
                $data[$column] = $input[$inputKey];
            }
        }

        if (array_key_exists('kind', $input)) {
            $this->assertUserKind($input['kind']);
            $data['kind'] = $input['kind'];
        }

        $targetKind = $data['kind'] ?? $routine->kind;
        if ($targetKind === Routine::KIND_SCRIPT && array_key_exists('script', $input)) {
            $data = [...$data, ...app(ScriptAdmission::class)->admit((string) $data['script'])];
        } elseif ($targetKind === Routine::KIND_SCRIPT
            && $this->booleanValue($input['isActive'] ?? $routine->is_active)
            && ! app(ScriptAdmission::class)->matches($routine)) {
            throw ValidationException::withMessages(['script' => 'Submit and validate a Ruby body before enabling this stale routine.']);
        } elseif ($targetKind === Routine::KIND_AGENT) {
            $data['script_runtime'] = null;
        }
        if (array_key_exists('isActive', $input)) {
            $data['is_active'] = $this->booleanValue($input['isActive']);
            if ($data['is_active']) {
                $data['consecutive_failures'] = 0;
            }
        }
        if (array_key_exists('keepHistory', $input)) {
            $data['keep_history'] = $this->booleanValue($input['keepHistory']);
        }

        $routine->update($data);

        if (array_key_exists('cronExpression', $input) || array_key_exists('timezone', $input)) {
            $routine->refreshNextRunAt();
        }

        return $routine->load(['agent', 'channel', 'createdBy']);
    }

    /** Move a user-managed routine to trash. */
    public function delete(User $actor, string $id): void
    {
        app(DefinitionTrash::class)->mutate($actor, workspace(), Routine::class, $id, 'delete');
    }

    /**
     * Built-in rows are skipped silently and reported as not deleted.
     *
     * @param  array<int, string>  $ids
     * @return array{deleted: int}
     */
    public function bulkDelete(User $actor, array $ids, bool $strict = false): array
    {
        return ['deleted' => app(DefinitionTrash::class)->deleteRoutines($actor, workspace(), $ids, $strict)];
    }

    /**
     * @param  array<int, string>  $ids
     * @return array{triggered: int, skipped: int}
     */
    public function bulkRun(array $ids): array
    {
        $routines = Routine::forWorkspace()
            ->whereIn('id', $ids)
            ->where('is_active', true)
            ->get();

        foreach ($routines as $routine) {
            $this->dispatch($routine);
        }

        return [
            'triggered' => $routines->count(),
            'skipped' => count($ids) - $routines->count(),
        ];
    }

    /**
     * Recent runs (newest first, at most 20) of one workspace routine.
     *
     * @return list<array<string, mixed>>
     */
    public function runs(string $id): array
    {
        return $this->runQuery($id)->orderByDesc('created_at')
            ->limit(20)
            ->get()
            ->map(fn (Task $task) => [
                'id' => $task->id,
                'title' => $task->title,
                'status' => $task->status,
                'runNumber' => $task->context['run_number'] ?? null,
                'version' => $task->context['routine_version'] ?? null,
                'causalityId' => $task->causality_id,
                'causalityDepth' => $task->causality_depth,
                'result' => $task->result,
                'agentName' => $task->agent?->name,
                'startedAt' => $task->started_at,
                'completedAt' => $task->completed_at,
                'createdAt' => $task->created_at,
            ])
            ->values()
            ->all();
    }

    public function run(string $id): void
    {
        $this->dispatch(Routine::forWorkspace()->findOrFail($id));
    }

    /**
     * @return array<int, string>
     */
    public function previewSchedule(string $cronExpression, string $timezone = 'UTC'): array
    {
        return array_map(
            fn ($run) => $run->toIso8601String(),
            (new RoutineSchedule($cronExpression, $timezone))->nextRuns(5),
        );
    }

    /** @return Builder<Routine> Workspace routine inventory for either HTTP contract. */
    public function routineQuery(): Builder
    {
        return Routine::forWorkspace()->with(['agent', 'channel', 'createdBy']);
    }

    /** @return Builder<Task> Queued task history for a caller-scoped routine ID. */
    public function runQuery(string $routineId): Builder
    {
        return Task::forWorkspace()
            ->with(['agent'])
            ->where('source', Task::SOURCE_ROUTINE)
            ->whereJsonContains('context->routine_id', $routineId);
    }

    /**
     * Return revision metadata for an already scoped parent. Source is omitted
     * from list queries and explicitly selected only for an individual revision.
     */
    public function revisionQuery(Routine $routine): QueryBuilder
    {
        return DB::table('routine_script_revisions')
            ->where('workspace_id', workspace()->id)
            ->where('routine_id', $routine->id)
            ->select(['id', 'runtime', 'source_digest', 'engine_digest', 'status', 'created_at']);
    }

    /** Read one immutable source without admitting or executing it. */
    public function revision(Routine $routine, string $revision): object
    {
        $row = $this->revisionQuery($routine)->addSelect('source')->where('id', $revision)->first();
        abort_if($row === null, 404);

        return $row;
    }

    /** Resolve an assigned agent inside this workspace, concealing foreign IDs. */
    public function assignedAgent(string $id): User
    {
        return User::query()->where('workspace_id', workspace()->id)
            ->where('type', 'agent')->findOrFail($id);
    }

    /**
     * Resolve the complete selection before any queued or destructive action.
     * Legacy bulk operations keep their historical best-effort behavior.
     *
     * @param  list<string>  $ids
     */
    public function assertSelectionExists(array $ids): void
    {
        abort_unless(Routine::forWorkspace()->whereIn('id', $ids)->count() === count($ids), 404);
    }

    /**
     * Resolve the next five instants for the public contract. A syntactically
     * valid schedule can still be impossible, such as February 31.
     *
     * @return array<int, Carbon>
     */
    public function scheduledTimes(string $expression, string $timezone): array
    {
        try {
            return (new RoutineSchedule($expression, $timezone))->nextRuns();
        } catch (RuntimeException) {
            throw ValidationException::withMessages(['cron_expression' => 'The cron expression has no upcoming occurrence.']);
        }
    }

    /** Manual dispatch; no trigger event, so the run starts a root chain. */
    public function dispatch(Routine $routine): void
    {
        if ($routine->isBuiltin()) {
            DispatchWithMutation::configure(RunBuiltinRoutineJob::dispatch($routine));

            return;
        }

        DispatchWithMutation::configure(RunRoutineJob::dispatch($routine));
    }

    /** @throws ValidationException */
    private function assertUserKind(mixed $kind): void
    {
        if (! in_array($kind, [Routine::KIND_AGENT, Routine::KIND_SCRIPT], true)) {
            throw ValidationException::withMessages(['kind' => "kind must be 'agent' or 'script'."]);
        }
    }

    /** @throws ValidationException */
    private function assertEditable(Routine $routine): void
    {
        if ($routine->isBuiltin()) {
            throw ValidationException::withMessages(['routine' => 'Built-in routines are managed by OpenCompany and cannot be edited or deleted.']);
        }
    }

    private function booleanValue(mixed $value): bool
    {
        return filter_var($value, FILTER_VALIDATE_BOOLEAN);
    }
}
