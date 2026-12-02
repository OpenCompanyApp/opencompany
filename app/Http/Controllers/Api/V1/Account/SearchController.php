<?php

namespace App\Http\Controllers\Api\V1\Account;

use App\Domain\Accounts\Application\WorkspaceSearch;
use App\Http\Requests\V1\Account\SearchRequest;
use App\Http\Resources\V1\Account\SearchResultResource;
use App\Http\Resources\V1\CursorResourceCollection;

/** Searches only the membership-selected workspace. */
class SearchController
{
    public function __invoke(SearchRequest $request, WorkspaceSearch $search): CursorResourceCollection
    {
        return new CursorResourceCollection($search->page(
            $request->actor(),
            workspace(),
            $request->validated('q'),
            $request->validated('type'),
            $request->limit(),
            $request->resultCursor(),
            $request->validated('user_type'),
        ), SearchResultResource::class);
    }
}
