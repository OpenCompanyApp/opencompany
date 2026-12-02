<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Governance\RunReverter;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\AgentRunResource;
use App\Http\Resources\V1\Work\RunReversionResource;
use App\Domain\Work\Application\WorkVisibility;
use Illuminate\Http\JsonResponse;

/** Exposes durable runs and their governed undo command in the active workspace. */
class AgentRunController
{
    public function __construct(private WorkVisibility $work) {}

    public function index(WorkCursorRequest $request): CursorResourceCollection
    {
        return new CursorResourceCollection(
            $this->work->runs($request->actor(), workspace())->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            AgentRunResource::class,
        );
    }

    public function show(EmptyRequest $request, string $workspace, string $run): AgentRunResource
    {
        return new AgentRunResource($this->work->runs($request->actor(), workspace())->findOrFail($run));
    }

    public function revert(EmptyRequest $request, string $workspace, string $run, RunReverter $reverter): JsonResponse
    {
        $record = $this->work->runs($request->actor(), workspace())->findOrFail($run);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $record, $reverter): JsonResponse {
            return (new RunReversionResource($reverter->revert(
                $record,
                $request->actor(),
            )))->response();
        });
    }
}
