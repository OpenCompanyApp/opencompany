<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Governance\RunReverter;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\AgentRunResource;
use App\Http\Resources\V1\Work\RunReversionResource;
use App\Models\AgentRunRecord;

/** Exposes durable runs and their governed undo command in the active workspace. */
class AgentRunController
{
    public function index(WorkCursorRequest $request): CursorResourceCollection
    {
        return new CursorResourceCollection(
            AgentRunRecord::forWorkspace()->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            AgentRunResource::class,
        );
    }

    public function show(EmptyRequest $request, string $workspace, string $run): AgentRunResource
    {
        return new AgentRunResource(AgentRunRecord::forWorkspace()->findOrFail($run));
    }

    public function revert(EmptyRequest $request, string $workspace, string $run, RunReverter $reverter): RunReversionResource
    {
        return new RunReversionResource($reverter->revert(
            AgentRunRecord::forWorkspace()->findOrFail($run),
            $request->actor(),
        ));
    }
}
