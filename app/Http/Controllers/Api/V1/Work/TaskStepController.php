<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Work\Application\ManageTasks;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\StepWriteRequest;
use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\TaskStepResource;
use App\Models\Task;
use Illuminate\Http\JsonResponse;

/** Reads and writes ordered steps through their workspace-scoped parent. */
class TaskStepController
{
    public function __construct(private ManageTasks $tasks) {}

    public function index(WorkCursorRequest $request, string $workspace, string $task): CursorResourceCollection
    {
        return new CursorResourceCollection(
            Task::forWorkspace()->findOrFail($task)->steps()
                ->whereNotNull('created_at')->reorder('created_at')->orderBy('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            TaskStepResource::class,
        );
    }

    public function show(EmptyRequest $request, string $workspace, string $task, string $step): TaskStepResource
    {
        return new TaskStepResource(Task::forWorkspace()->findOrFail($task)->steps()->findOrFail($step));
    }

    public function store(StepWriteRequest $request, string $workspace, string $task, IdempotentReplay $replay): JsonResponse
    {
        Task::forWorkspace()->findOrFail($task);

        return $replay->run($request, function () use ($request, $task): JsonResponse {
            $step = $this->tasks->addStep($task, [
                'description' => $request->validated('description'),
                'type' => $request->validated('step_type', 'action'),
            ]);

            return (new TaskStepResource($step))->response()->setStatusCode(201);
        });
    }

    public function update(StepWriteRequest $request, string $workspace, string $task, string $step): TaskStepResource
    {
        $data = $request->validated();
        if (isset($data['step_type'])) {
            $data['stepType'] = $data['step_type'];
        }

        return new TaskStepResource($this->tasks->updateStep($task, $step, $data));
    }

    public function complete(EmptyRequest $request, string $workspace, string $task, string $step): TaskStepResource
    {
        return new TaskStepResource($this->tasks->completeStep($task, $step));
    }
}
