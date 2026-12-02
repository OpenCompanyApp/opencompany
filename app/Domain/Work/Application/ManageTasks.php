<?php

namespace App\Domain\Work\Application;

use App\Events\TaskUpdated;
use App\Events\WorkTaskChanged;
use App\Jobs\AgentRespondJob;
use App\Jobs\ExecuteAgentTaskJob;
use App\Jobs\RunRoutineJob;
use App\Models\AgentRunRecord;
use App\Models\Channel;
use App\Models\ListItem;
use App\Models\Routine;
use App\Models\Task;
use App\Models\TaskStep;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Contracts\Pagination\LengthAwarePaginator;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/**
 * Workspace task management use cases.
 *
 * Tasks are OpenCompany work records, not generic queue jobs. This service owns
 * the workspace-scoped query shape, lifecycle transitions, task-step mutations,
 * and the decision to hand assigned work to the AgentRuntime queue.
 */
class ManageTasks
{
    public function __construct(private WorkVisibility $visibility) {}

    /** @return Builder<Task> */
    public function visible(User $actor, ?Workspace $workspace = null): Builder
    {
        return $this->visibility->tasks($actor, $workspace ?? workspace());
    }

    /** Resolve before loading steps, traversing relationships, or replaying a write. */
    public function find(User $actor, string $id): Task
    {
        return $this->visibility->task($actor, workspace(), $id) ?? throw (new ModelNotFoundException)->setModel(Task::class);
    }

    /** @return Builder<Task> */
    public function subtasks(User $actor, string $id): Builder
    {
        $parent = $this->find($actor, $id);

        return $this->summaries($actor, $this->visible($actor)->where('parent_task_id', $parent->id));
    }

    /**
     * @param  array<string, mixed>  $filters
     * @return array<string, mixed>
     */
    public function list(User $actor, array $filters): array
    {
        $query = $this->visibility->withVisibleParent($actor, $this->query($actor, $filters), workspace())->with(['channel', 'steps']);

        $query->orderBy($filters['orderBy'] ?? 'created_at', $filters['orderDir'] ?? 'desc');

        /** @var LengthAwarePaginator $paginated */
        $paginated = $query->paginate((int) ($filters['perPage'] ?? 50));
        $rootIds = $paginated->getCollection()->pluck('id')->toArray();

        if ($rootIds !== []) {
            $subtasks = $this->visibility->withVisibleParent($actor, $this->visible($actor), workspace())->whereIn('parent_task_id', $rootIds)
                ->with(['agent', 'requester', 'channel', 'steps'])
                ->orderBy('created_at')
                ->get();
            $paginated->setCollection($paginated->getCollection()->concat($subtasks));
        }

        $paginated->getCollection()->transform(function (Task $task) {
            $task->makeHidden(['context']);

            return $task;
        });

        return array_merge($paginated->toArray(), [
            'counts' => $this->counts($actor),
        ]);
    }

    /**
     * Root tasks matching the requested filters. Legacy and public lists use
     * the same selection; each transport owns how it paginates descendants.
     *
     * @param  array<string, mixed>  $filters
     * @return Builder<Task>
     */
    public function query(User $actor, array $filters): Builder
    {
        $query = $this->visible($actor)
            ->whereNull('parent_task_id')
            ->with(['agent', 'requester']);

        foreach (['status', 'agentId', 'requesterId', 'channelId', 'type', 'priority', 'source'] as $filter) {
            if (! array_key_exists($filter, $filters)) {
                continue;
            }

            match ($filter) {
                'status' => $query->whereIn('status', is_array($filters[$filter]) ? $filters[$filter] : [$filters[$filter]]),
                'agentId' => $query->where('agent_id', $filters[$filter]),
                'requesterId' => $query->where('requester_id', $filters[$filter]),
                'channelId' => $query->where('channel_id', $filters[$filter]),
                default => $query->where($filter, $filters[$filter]),
            };
        }

        if (! empty($filters['search'])) {
            $search = $filters['search'];
            $query->where(function ($q) use ($search) {
                $q->whereLike('title', "%{$search}%")
                    ->orWhereLike('description', "%{$search}%");
            });
        }

        return $query;
    }

    /** @return array{total: int, pending: int, active: int, completed: int} */
    public function counts(User $actor): array
    {
        $byStatus = $this->visible($actor)->whereNull('parent_task_id')
            ->selectRaw('status, count(*) as count')->groupBy('status')->pluck('count', 'status');

        return [
            'total' => (int) $byStatus->sum(),
            'pending' => (int) ($byStatus['pending'] ?? 0),
            'active' => (int) ($byStatus['active'] ?? 0),
            'completed' => (int) ($byStatus['completed'] ?? 0),
        ];
    }

    public function show(User $actor, string $id): Task
    {
        return $this->visibility->withVisibleParent($actor, $this->visible($actor), workspace())->with([
            'agent',
            'requester',
            'channel',
            'listItem',
            'parentTask' => fn ($relation) => $this->legacyRelatedTask($actor, $relation),
            'subtasks' => fn ($relation) => $this->legacyRelatedTask($actor, $relation)->with('agent'),
            'steps',
        ])->findOrFail($id);
    }

    /**
     * @param  BelongsTo<Task, Task>|HasMany<Task, Task>  $relation
     * @return Builder<Task>
     */
    private function visibleTaskRelation(User $actor, BelongsTo|HasMany $relation): Builder
    {
        return $this->visibility->constrain($relation->getQuery(), $actor, workspace());
    }

    /**
     * @param  BelongsTo<Task, Task>|HasMany<Task, Task>  $relation
     * @return Builder<Task>
     */
    private function legacyRelatedTask(User $actor, BelongsTo|HasMany $relation): Builder
    {
        return $this->visibility->withVisibleParent($actor, $this->visibleTaskRelation($actor, $relation), workspace());
    }

    /**
     * Public projections use explicit scopes for related records, including
     * historical rows imported before reference validation was in place.
     *
     * @param  Builder<Task>  $query
     * @return Builder<Task>
     */
    public function summaries(User $actor, Builder $query, ?Workspace $tenant = null): Builder
    {
        $tenant ??= workspace();
        $actors = app(WorkspaceActors::class);

        return $this->visibility->withVisibleParent($actor, $query, $tenant)->with([
            'agent' => fn ($relation) => $actors->constrain($relation->getQuery(), $tenant),
            'requester' => fn ($relation) => $actors->constrain($relation->getQuery(), $tenant),
        ])->withCount($this->progressCounts($actor, $tenant));
    }

    public function detail(User $actor, string $id): Task
    {
        $tenant = workspace();

        return $this->summaries($actor, $this->visible($actor))->with([
            'channel' => fn ($relation) => $relation->where('workspace_id', $tenant->id),
            'listItem' => fn ($relation) => $relation->where('workspace_id', $tenant->id),
            'parentTask' => fn ($relation) => $this->summaries($actor, $this->visibleTaskRelation($actor, $relation)),
            'subtasks' => fn ($relation) => $this->summaries($actor, $this->visibleTaskRelation($actor, $relation))
                ->orderBy('created_at')->orderBy('id'),
            'steps' => fn ($relation) => $relation->orderBy('id'),
            'agentRun' => fn ($relation) => $relation->whereIn('id', $this->visibility->runs($actor, $tenant)->select('id')),
        ])->findOrFail($id);
    }

    /** Re-read the result in its workspace even when a synchronous job reset the binding. */
    public function refreshSummary(User $actor, Task $task): Task
    {
        $tenant = $task->workspace()->firstOrFail();

        return $this->summaries($actor, $this->visible($actor, $tenant), $tenant)->findOrFail($task->id);
    }

    /** @return array<string|int, mixed> */
    private function progressCounts(User $actor, Workspace $tenant): array
    {
        return [
            'subtasks' => fn ($query) => $query->whereIn($query->qualifyColumn('id'), $this->visible($actor, $tenant)->select('id')),
            'steps',
            'steps as completed_steps_count' => fn ($query) => $query->where('status', TaskStep::STATUS_COMPLETED),
        ];
    }

    /**
     * @param  array<string, mixed>  $data
     */
    public function create(User $actor, array $data): Task
    {
        $this->assertWorkspaceReferences($actor, $data);

        $task = Task::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => workspace()->id,
            'title' => $data['title'] ?? null,
            'description' => $data['description'] ?? null,
            'type' => $data['type'] ?? Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => $data['priority'] ?? Task::PRIORITY_NORMAL,
            'agent_id' => $data['agentId'] ?? null,
            'requester_id' => $data['requesterId'] ?? null,
            'channel_id' => $data['channelId'] ?? null,
            'list_item_id' => $data['listItemId'] ?? null,
            'parent_task_id' => $data['parentTaskId'] ?? null,
            'source' => $data['source'] ?? Task::SOURCE_MANUAL,
            'context' => $data['context'] ?? null,
            'due_at' => $data['dueAt'] ?? null,
        ]);

        DB::afterCommit(fn () => safeBroadcast(new TaskUpdated($task, 'created'), 'task created'));

        return $this->mutationProjection($actor, $task);
    }

    /**
     * @param  array<string, mixed>  $data
     */
    public function update(User $actor, string $id, array $data, bool $protectRuntime = false): Task
    {
        $task = DB::transaction(function () use ($actor, $id, $data, $protectRuntime): Task {
            $task = $this->visible($actor)->lockForUpdate()->findOrFail(Str::isUuid($id) ? $id : null);
            $this->assertWorkspaceReferences($actor, $data, $task);
            // A live or runtime-authored task can carry dispatch and on-behalf-of
            // context tied to its agent/channel. Reassigning it would change who
            // executes that existing intent.
            if ($protectRuntime && array_intersect(['agentId', 'channelId'], array_keys($data)) !== []
                && ($task->source !== Task::SOURCE_MANUAL || ! $task->isPending() || $task->agentRun()->exists())) {
                throw new \DomainException('Only a pending manual task without a run may be reassigned.');
            }

            $updates = array_intersect_key($data, array_flip([
                'title', 'description', 'type', 'priority', 'context', 'result',
            ]));

            foreach (['agentId' => 'agent_id', 'channelId' => 'channel_id', 'dueAt' => 'due_at'] as $input => $column) {
                if (array_key_exists($input, $data)) {
                    $updates[$column] = $data[$input];
                }
            }

            $task->update($updates);

            return $task;
        });
        safeBroadcast(new TaskUpdated($task, 'updated'), 'task updated');

        return $this->mutationProjection($actor, $task);
    }

    public function delete(User $actor, string $id): void
    {
        $task = DB::transaction(function () use ($actor, $id): Task {
            $task = $this->visible($actor)->lockForUpdate()->findOrFail(Str::isUuid($id) ? $id : null);
            if (! $task->isTerminal() && $task->agentRun()->exists()) {
                throw new \DomainException('Running or queued agent tasks must be cancelled before deletion.');
            }
            $task->delete();

            return $task;
        });

        safeBroadcast(new WorkTaskChanged($task), 'task deleted');
    }

    public function start(User $actor, string $id): Task
    {
        // Sync queue adapters can reset the workspace binding while dispatching.
        $tenant = workspace();
        $task = DB::transaction(function () use ($actor, $id, $tenant): Task {
            $task = $this->visible($actor, $tenant)->lockForUpdate()->findOrFail(Str::isUuid($id) ? $id : null);

            if (! $task->isPending()) {
                throw new \DomainException("Only pending tasks can be started; task [{$task->id}] is [{$task->status}].");
            }

            $this->assertWorkspaceReferences($actor, [
                'agentId' => $task->agent_id,
                'channelId' => $task->channel_id,
                'parentTaskId' => $task->parent_task_id,
                'listItemId' => $task->list_item_id,
            ], $task);

            if ($task->agent_id) {
                $this->ensureRunForTask($task);
            }

            $task->start();

            return $task;
        });

        if ($task->agent_id) {
            $this->dispatchOrRestoreWaiting($task);
        }

        DB::afterCommit(fn () => safeBroadcast(new TaskUpdated($task, 'started'), 'task started'));

        return $this->mutationProjection($actor, $task, $tenant);
    }

    /** The Mini App supplies its signed workspace explicitly because it has no browser session. */
    public function transition(User $actor, string $id, string $action, mixed $payload = null, ?Workspace $workspace = null): Task
    {
        $tenant = $workspace ?? workspace();
        $task = $this->applyTransition($this->visible($actor, $tenant), $id, $action, $payload);

        return $this->mutationProjection($actor, $task, $tenant);
    }

    /**
     * Telegram lane commands already authorize the connected conversation.
     * Their authority is limited to tasks in that lane, including cascades.
     */
    public function transitionInTelegramChannel(Channel $channel, string $id, string $action): void
    {
        $visible = Task::query()->where('workspace_id', $channel->workspace_id)->where('channel_id', $channel->id);
        $this->applyTransition($visible, $id, $action, null);
    }

    /**
     * Claim and transition visible work, and constrain cancellation cascades
     * to the same authority as the task that initiated them.
     *
     * @param  Builder<Task>  $visible
     */
    private function applyTransition(Builder $visible, string $id, string $action, mixed $payload): Task
    {
        $shouldDispatch = false;
        $task = DB::transaction(function () use ($id, $action, $payload, $visible, &$shouldDispatch): Task {
            $task = (clone $visible)->lockForUpdate()->findOrFail(Str::isUuid($id) ? $id : null);

            match ($action) {
                'pause' => $task->pause(),
                'resume' => (function () use ($task, &$shouldDispatch): void {
                    $task->resume();
                    if ($task->agent_id) {
                        $this->ensureRunForTask($task);
                        $shouldDispatch = true;
                    }
                    $task->start();
                })(),
                'complete' => $task->complete($payload),
                'fail' => $task->fail($payload),
                'cancel' => $task->cancel(fn (Builder $children) => $children->whereIn('tasks.id', (clone $visible)->select('tasks.id'))),
                default => throw new \InvalidArgumentException("Unknown task action [{$action}]"),
            };

            return $task;
        });

        if ($shouldDispatch) {
            $this->dispatchOrRestoreWaiting($task);
        }

        $eventAction = match ($action) {
            'resume' => 'started',
            'pause' => 'paused',
            'complete' => 'completed',
            'fail' => 'failed',
            'cancel' => 'cancelled',
        };
        DB::afterCommit(fn () => safeBroadcast(new TaskUpdated($task, $eventAction), "task {$action}"));

        return $task;
    }

    /** @return HasMany<TaskStep, Task> */
    public function stepQuery(User $actor, string $id): HasMany
    {
        return $this->find($actor, $id)->steps();
    }

    /**
     * @return Collection<int, TaskStep>
     */
    public function steps(User $actor, string $id)
    {
        return $this->stepQuery($actor, $id)
            ->orderBy('created_at')
            ->get();
    }

    /**
     * @param  array<string, mixed>  $data
     */
    public function addStep(User $actor, string $id, array $data): TaskStep
    {
        $task = $this->find($actor, $id);

        $step = $task->addStep(
            $data['description'] ?? '',
            $data['type'] ?? TaskStep::TYPE_ACTION,
            $data['metadata'] ?? [],
        );
        DB::afterCommit(fn () => safeBroadcast(new TaskUpdated($task, 'progress'), 'task step created'));

        return $step;
    }

    /**
     * @param  array<string, mixed>  $data
     */
    public function updateStep(User $actor, string $taskId, string $stepId, array $data): TaskStep
    {
        $task = $this->find($actor, $taskId);
        $step = $task->steps()
            ->where('id', $stepId)
            ->firstOrFail();

        $updates = array_intersect_key($data, array_flip(['description', 'metadata']));
        if (array_key_exists('stepType', $data)) {
            $updates['step_type'] = $data['stepType'];
        }

        $step->update($updates);
        safeBroadcast(new TaskUpdated($task, 'progress'), 'task step updated');

        return $step;
    }

    public function completeStep(User $actor, string $taskId, string $stepId): TaskStep
    {
        $task = $this->find($actor, $taskId);

        return DB::transaction(function () use ($task, $stepId): TaskStep {
            $step = $task->steps()->whereKey($stepId)->lockForUpdate()->firstOrFail();
            if (! $step->isCompleted()) {
                $step->complete();
                DB::afterCommit(fn () => safeBroadcast(new TaskUpdated($task, 'progress'), 'task step completed'));
            }

            return $step;
        });
    }

    /**
     * Validate every caller-supplied relationship against the active workspace.
     * IDs are never trusted merely because the parent Task is scoped.
     *
     * @param  array<string, mixed>  $data
     */
    public function assertWorkspaceReferences(User $actor, array $data, ?Task $task = null): void
    {
        $workspaceId = workspace()->id;

        if (($agentId = $data['agentId'] ?? null) !== null && ! User::query()
            ->whereKey($agentId)
            ->where('type', 'agent')
            ->where('workspace_id', $workspaceId)
            ->exists()) {
            throw new UnknownTaskReference('The assigned agent does not belong to the active workspace.');
        }

        if (($requesterId = $data['requesterId'] ?? null) !== null && ! User::query()
            ->whereKey($requesterId)
            ->where(function ($query) use ($workspaceId): void {
                $query->where('workspace_id', $workspaceId)
                    ->orWhereHas('workspaces', fn ($membership) => $membership->where('workspaces.id', $workspaceId));
            })
            ->exists()) {
            throw new UnknownTaskReference('The requester does not belong to the active workspace.');
        }

        if (($channelId = $data['channelId'] ?? null) !== null && ! $this->visibility->channels($actor, workspace())->whereKey($channelId)->exists()) {
            throw new UnknownTaskReference('The channel does not belong to the active workspace.');
        }

        if (($parentTaskId = $data['parentTaskId'] ?? null) !== null) {
            if (! Str::isUuid($parentTaskId) || $task?->id === $parentTaskId || ! $this->visible($actor)->whereKey($parentTaskId)->exists()) {
                throw new UnknownTaskReference('The parent task does not belong to the active workspace.');
            }
        }

        if (($listItemId = $data['listItemId'] ?? null) !== null && ! ListItem::forWorkspace()->whereKey($listItemId)->exists()) {
            throw new UnknownTaskReference('The list item does not belong to the active workspace.');
        }
    }

    /** Legacy clients serialize the returned model, so filter the parent ID here too. */
    private function mutationProjection(User $actor, Task $task, ?Workspace $tenant = null): Task
    {
        return $this->visibility->withVisibleParent($actor, $this->visible($actor, $tenant), $tenant ?? workspace())
            ->with(['agent', 'requester', 'channel', 'steps'])->findOrFail($task->id);
    }

    private function ensureRunForTask(Task $task): AgentRunRecord
    {
        $kind = match ($task->source) {
            Task::SOURCE_ROUTINE => (($task->context['routine_kind'] ?? null) === Routine::KIND_SCRIPT
                ? AgentRunRecord::KIND_ROUTINE_SCRIPT
                : AgentRunRecord::KIND_ROUTINE_AGENT),
            Task::SOURCE_CHAT, Task::SOURCE_AGENT_DELEGATION, Task::SOURCE_AGENT_ASK, Task::SOURCE_AGENT_NOTIFY => AgentRunRecord::KIND_CHAT,
            default => AgentRunRecord::KIND_ASSIGNED_TASK,
        };

        $maxAttempts = in_array($kind, [AgentRunRecord::KIND_ROUTINE_AGENT, AgentRunRecord::KIND_ROUTINE_SCRIPT], true) ? 2 : 3;
        $run = AgentRunRecord::ensureForTask($task, $kind, $maxAttempts);
        if ($run->status === AgentRunRecord::STATUS_WAITING) {
            $run->markQueued();
        }

        return $run;
    }

    /**
     * Dispatch the physical adapter for an already-claimed active Task.
     */
    private function dispatchTask(Task $task): void
    {
        $task->loadMissing(['agent', 'triggerMessage', 'agentRun']);

        if (in_array($task->source, [Task::SOURCE_CHAT, Task::SOURCE_AGENT_DELEGATION, Task::SOURCE_AGENT_ASK, Task::SOURCE_AGENT_NOTIFY], true)) {
            if (! $task->agent) {
                throw new \DomainException('Chat task cannot be dispatched without an agent.');
            }

            if ($task->triggerMessage && $task->channel_id) {
                AgentRespondJob::dispatch($task->triggerMessage, $task->agent, $task->channel_id, $task->id);

                return;
            }

            // Older/imported chat tasks may predate durable trigger-message
            // correlation. They cannot safely reconstruct a chat response, but
            // they still contain a complete task description. Execute them via
            // the assigned-task adapter instead of leaving an active task with
            // no physical queue job after resume.
            ExecuteAgentTaskJob::dispatch($task);

            return;
        }

        if ($task->source === Task::SOURCE_ROUTINE) {
            $routineId = $task->context['routine_id'] ?? null;
            $routine = Routine::forWorkspace()->find($routineId);
            if (! $routine || ! $task->agentRun?->dispatch_key) {
                throw new \DomainException('Routine task cannot be resumed without its routine and dispatch key.');
            }

            RunRoutineJob::dispatch($routine, $task->agentRun->dispatch_key);

            return;
        }

        ExecuteAgentTaskJob::dispatch($task);
    }

    /**
     * Keep a synchronous dispatch failure from stranding an active task with
     * no physical job. Database-queue dispatch failures are unambiguous: if the
     * insert throws, the task is returned to a visible waiting state and can be
     * resumed after the queue/storage problem is repaired.
     */
    private function dispatchOrRestoreWaiting(Task $task): void
    {
        try {
            $this->dispatchTask($task);
        } catch (\Throwable $exception) {
            $task = DB::transaction(function () use ($task, $exception): Task {
                $locked = Task::query()->where('workspace_id', $task->workspace_id)->lockForUpdate()->findOrFail($task->id);

                if ($locked->status === Task::STATUS_ACTIVE) {
                    $locked->pause();
                }
                $locked->agentRun?->markWaiting($exception->getMessage());

                return $locked;
            });

            safeBroadcast(new TaskUpdated($task, 'paused'), 'task dispatch failed');

            throw $exception;
        }
    }
}
