<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Work\Application\ManageTasks;
use App\Domain\Work\Application\UnknownTaskReference;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\TaskListRequest;
use App\Http\Requests\V1\Work\TaskTransitionRequest;
use App\Http\Requests\V1\Work\TaskWriteRequest;
use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\TaskCountsResource;
use App\Http\Resources\V1\Work\TaskDetailResource;
use App\Http\Resources\V1\Work\TaskResource;
use App\Models\Task;
use App\Models\User;
use DomainException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Carbon;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;
use Symfony\Component\HttpKernel\Exception\NotFoundHttpException;

/** Translates workspace task operations into the public work contract. */
class TaskController
{
    public function __construct(private ManageTasks $tasks) {}

    public function index(TaskListRequest $request): CursorResourceCollection
    {
        $filters = $this->taskInput($request->validated());
        if (isset($filters['status'])) {
            $filters['status'] = explode(',', $filters['status']);
        }

        $query = $this->apply(fn () => $this->tasks->summaries($this->tasks->query($filters)), $filters);

        return new CursorResourceCollection(
            $query->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            TaskResource::class,
        );
    }

    public function counts(EmptyRequest $request): TaskCountsResource
    {
        return new TaskCountsResource($this->tasks->counts());
    }

    public function show(EmptyRequest $request, string $workspace, string $task): TaskDetailResource
    {
        return new TaskDetailResource($this->tasks->detail($task));
    }

    public function subtasks(WorkCursorRequest $request, string $workspace, string $task): CursorResourceCollection
    {
        $parent = Task::forWorkspace()->findOrFail($task);

        return new CursorResourceCollection(
            $this->tasks->summaries(Task::forWorkspace()->where('parent_task_id', $parent->id))
                ->whereNotNull('created_at')->orderBy('created_at')->orderBy('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            TaskResource::class,
        );
    }

    public function store(TaskWriteRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $data = $this->taskInput($request->validated());
        $data['requesterId'] = (string) $request->actor()->id;

        return $this->apply(fn () => $replay->run($request, function () use ($data, $request): JsonResponse {
            $created = $this->tasks->create($data, $request->actor());

            return (new TaskResource($this->tasks->refreshSummary($created)))->response()->setStatusCode(201);
        }), $data, $request->actor());
    }

    public function update(TaskWriteRequest $request, string $workspace, string $task): TaskResource
    {
        $data = $this->taskInput($request->validated());

        $updated = $this->apply(fn () => $this->tasks->update($task, $data, protectRuntime: true));

        return new TaskResource($this->tasks->refreshSummary($updated));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $task): Response
    {
        $this->apply(fn () => $this->tasks->delete($task));

        return response()->noContent();
    }

    public function transition(TaskTransitionRequest $request, string $workspace, string $task): JsonResponse
    {
        $input = $request->validated();
        $action = $input['action'];
        $payload = $input['result'] ?? $input['reason'] ?? null;

        $this->tasks->detail($task);

        return app(IdempotentReplay::class)->run($request, function () use ($action, $payload, $task): JsonResponse {
            $updated = $this->apply(fn () => $action === 'start'
                ? $this->tasks->start($task)
                : $this->tasks->transition($task, $action, $payload));

            return (new TaskResource($this->tasks->refreshSummary($updated)))->response();
        });
    }

    /**
     * Translate the older service input keys at one boundary. Runtime jobs and
     * the unversioned API still use those keys until cutover.
     *
     * @param  array<string, mixed>  $input
     * @return array<string, mixed>
     */
    private function taskInput(array $input): array
    {
        $keys = [
            'agent_id' => 'agentId', 'channel_id' => 'channelId',
            'requester_id' => 'requesterId', 'due_at' => 'dueAt',
            'parent_task_id' => 'parentTaskId', 'list_item_id' => 'listItemId',
        ];
        $values = [];
        foreach ($input as $key => $value) {
            $values[$keys[$key] ?? $key] = $value;
        }

        if (isset($values['dueAt'])) {
            $values['dueAt'] = Carbon::parse($values['dueAt'])->utc();
        }

        return $values;
    }

    /**
     * Map domain refusals without disguising unexpected queue/storage errors.
     *
     * @template TResult
     *
     * @param  callable(): TResult  $operation
     * @param  array<string, mixed>  $references
     * @return TResult
     */
    private function apply(callable $operation, array $references = [], ?User $actor = null): mixed
    {
        try {
            $this->tasks->assertWorkspaceReferences($references, actor: $actor);

            return $operation();
        } catch (UnknownTaskReference) {
            throw new NotFoundHttpException;
        } catch (DomainException $exception) {
            throw new ConflictHttpException($exception->getMessage(), $exception);
        }
    }
}
