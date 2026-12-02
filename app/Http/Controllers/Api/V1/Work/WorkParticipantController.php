<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Work\Application\WorkspaceActors;
use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\WorkActorResource;

/** Directory of actors available to filter tasks and activity. */
class WorkParticipantController
{
    public function __invoke(WorkCursorRequest $request, WorkspaceActors $actors): CursorResourceCollection
    {
        return new CursorResourceCollection(
            $actors->query()
                ->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            WorkActorResource::class,
        );
    }
}
