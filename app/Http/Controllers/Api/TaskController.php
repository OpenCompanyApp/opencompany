<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\ManageTasks;
use App\Http\Controllers\Controller;
use App\Models\Task;
use App\Models\TaskStep;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/**
 * API adapter for workspace tasks.
 *
 * Task query shape, lifecycle transitions, step mutations, and agent dispatch
 * decisions live in the Work domain context. This controller only translates
 * HTTP request/response details for the task UI.
 */
class TaskController extends Controller
{
    public function __construct(private ManageTasks $tasks) {}

    /**
     * @return array<string, mixed>
     */
    public function index(Request $request): array
    {
        return $this->tasks->list($request->user(), $request->all());
    }

    public function show(Request $request, string $id): Task
    {
        return $this->tasks->show($request->user(), $id);
    }

    public function store(Request $request): Task
    {
        $validated = $request->validate([
            'title' => ['required', 'string', 'max:255'],
            'description' => ['nullable', 'string'],
            'type' => ['nullable', 'string', 'in:ticket,request,analysis,content,research,custom'],
            'priority' => ['nullable', 'string', 'in:low,normal,high,urgent'],
            'agentId' => ['nullable', 'string'],
            'requesterId' => ['nullable', 'string'],
            'channelId' => ['nullable', 'string'],
            'listItemId' => ['nullable', 'string'],
            'parentTaskId' => ['nullable', 'string'],
            'source' => ['nullable', 'string'],
            'context' => ['nullable', 'array'],
            'dueAt' => ['nullable', 'date'],
        ]);

        return $this->tasks->create($request->user(), $validated);
    }

    public function update(Request $request, string $id): Task
    {
        $validated = $request->validate([
            'title' => ['sometimes', 'string', 'max:255'],
            'description' => ['sometimes', 'nullable', 'string'],
            'type' => ['sometimes', 'string', 'in:ticket,request,analysis,content,research,custom'],
            'priority' => ['sometimes', 'string', 'in:low,normal,high,urgent'],
            'agentId' => ['sometimes', 'nullable', 'string'],
            'channelId' => ['sometimes', 'nullable', 'string'],
            'context' => ['sometimes', 'nullable', 'array'],
            'result' => ['sometimes', 'nullable', 'array'],
            'dueAt' => ['sometimes', 'nullable', 'date'],
        ]);

        return $this->tasks->update($request->user(), $id, $validated, protectRuntime: true);
    }

    public function destroy(Request $request, string $id): JsonResponse
    {
        $this->tasks->delete($request->user(), $id);

        return response()->json(['success' => true]);
    }

    public function start(Request $request, string $id): Task
    {
        return $this->tasks->start($request->user(), $id);
    }

    public function pause(Request $request, string $id): Task
    {
        return $this->tasks->transition($request->user(), $id, 'pause');
    }

    public function resume(Request $request, string $id): Task
    {
        return $this->tasks->transition($request->user(), $id, 'resume');
    }

    public function complete(Request $request, string $id): Task
    {
        return $this->tasks->transition($request->user(), $id, 'complete', $request->input('result'));
    }

    public function fail(Request $request, string $id): Task
    {
        return $this->tasks->transition($request->user(), $id, 'fail', $request->input('reason'));
    }

    public function cancel(Request $request, string $id): Task
    {
        return $this->tasks->transition($request->user(), $id, 'cancel');
    }

    /**
     * @return Collection<int, TaskStep>
     */
    public function steps(Request $request, string $id)
    {
        return $this->tasks->steps($request->user(), $id);
    }

    public function addStep(Request $request, string $id): TaskStep
    {
        return $this->tasks->addStep($request->user(), $id, $request->all());
    }

    public function updateStep(Request $request, string $taskId, string $stepId): TaskStep
    {
        return $this->tasks->updateStep($request->user(), $taskId, $stepId, $request->all());
    }

    public function completeStep(Request $request, string $taskId, string $stepId): TaskStep
    {
        return $this->tasks->completeStep($request->user(), $taskId, $stepId);
    }
}
