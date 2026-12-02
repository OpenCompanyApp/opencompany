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

        $query = $this->apply($request, fn () => $this->tasks->summaries($request->actor(), $this->tasks->query($request->actor(), $filters)), $filters);

        return new CursorResourceCollection(
            $query->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            TaskResource::class,
        );
    }

    public function counts(EmptyRequest $request): TaskCountsResource
    {
        return new TaskCountsResource($this->tasks->counts($request->actor()));
    }

    public function show(EmptyRequest $request, string $workspace, string $task): TaskDetailResource
    {
        return new TaskDetailResource($this->tasks->detail($request->actor(), $task));
    }

    public function subtasks(WorkCursorRequest $request, string $workspace, string $task): CursorResourceCollection
    {
        return new CursorResourceCollection(
            $this->tasks->subtasks($request->actor(), $task)
                ->whereNotNull('created_at')->orderBy('created_at')->orderBy('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            TaskResource::class,
        );
    }

    public function store(TaskWriteRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $data = $this->taskInput($request->validated());
        $data['requesterId'] = (string) $request->actor()->id;

        $this->apply($request, fn () => null, $data);

        return $replay->run($request, function () use ($request, $data): JsonResponse {
            $created = $this->apply($request, fn () => $this->tasks->create($request->actor(), $data));

            return (new TaskResource($this->tasks->refreshSummary($request->actor(), $created)))->response()->setStatusCode(201);
        });
    }

    public function update(TaskWriteRequest $request, string $workspace, string $task): TaskResource
    {
        $data = $this->taskInput($request->validated());

        $updated = $this->apply($request, fn () => $this->tasks->update($request->actor(), $task, $data, protectRuntime: true));

        return new TaskResource($this->tasks->refreshSummary($request->actor(), $updated));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $task): Response
    {
        $this->apply($request, fn () => $this->tasks->delete($request->actor(), $task));

        return response()->noContent();
    }

    public function transition(TaskTransitionRequest $request, string $workspace, string $task): JsonResponse
    {
        $input = $request->validated();
        $action = $input['action'];
        $payload = $input['result'] ?? $input['reason'] ?? null;

        $actor = $request->actor();
        $this->tasks->find($actor, $task);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $actor, $action, $payload, $task): JsonResponse {
            $updated = $this->apply($request, fn () => $action === 'start'
                ? $this->tasks->start($actor, $task)
                : $this->tasks->transition($actor, $task, $action, $payload));

            return (new TaskResource($this->tasks->refreshSummary($actor, $updated)))->response();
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
    private function apply(\App\Http\Requests\V1\V1Request $request, callable $operation, array $references = []): mixed
    {
        try {
            $this->tasks->assertWorkspaceReferences($request->actor(), $references);

            return $operation();
        } catch (UnknownTaskReference) {
            throw new NotFoundHttpException;
        } catch (DomainException $exception) {
            throw new ConflictHttpException($exception->getMessage(), $exception);
        }
    }
}
