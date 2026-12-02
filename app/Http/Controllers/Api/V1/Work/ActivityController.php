<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Work\Application\WorkspaceActivity;
use App\Domain\Work\Application\WorkspaceActors;
use App\Http\Requests\V1\Work\ActivityListRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\ActivityResource;
use Illuminate\Pagination\CursorPaginator;
use stdClass;

/** Reads the workspace timeline with cursor pagination. */
class ActivityController
{
    public function __invoke(ActivityListRequest $request, WorkspaceActivity $activity, WorkspaceActors $actors): CursorResourceCollection
    {
        $actorId = $request->validated('actor_id');
        if ($actorId !== null) {
            $actors->query()->findOrFail($actorId);
        }

        /** @var CursorPaginator<int, stdClass> $page */
        $page = $activity->query($request->actor(), $request->validated())
            ->orderByDesc('occurred_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $request->position('occurred_at'));

        $activity->addActors($page->getCollection());

        return new CursorResourceCollection($page, ActivityResource::class);
    }
}
