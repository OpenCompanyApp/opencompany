<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Http\Requests\V1\Work\WorkCursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\WorkActorResource;
use App\Models\User;

/** Directory of actors available to filter tasks and activity. */
class WorkParticipantController
{
    public function __invoke(WorkCursorRequest $request): CursorResourceCollection
    {
        return new CursorResourceCollection(
            User::query()->where(fn ($query) => $query
                ->where(fn ($agent) => $agent->where('type', 'agent')->where('workspace_id', workspace()->id))
                ->orWhereHas('workspaces', fn ($member) => $member->where('workspaces.id', workspace()->id)))
                ->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            WorkActorResource::class,
        );
    }
}
