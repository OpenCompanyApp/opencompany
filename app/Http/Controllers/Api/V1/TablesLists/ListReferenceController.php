<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\AssigneeResource;
use App\Http\Resources\V1\TablesLists\ListChannelResource;

/** Minimal workspace directories for the item editor's assignment fields. */
final class ListReferenceController extends AreaController
{
    public function assignees(CursorRequest $request, ManageLists $lists): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, $lists->assignees(workspace()), AssigneeResource::class, ['name' => 'asc', 'id' => 'asc']);
    }

    public function channels(CursorRequest $request, AuthorizationScopes $scopes): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $channels = $scopes->readableChannels($request->actor(), workspace())->whereNotIn('id', function ($query): void {
            $query->select('channel_id')->from('routines')->whereNotNull('channel_id');
        });

        return $this->page($request, $channels, ListChannelResource::class, ['id' => 'asc']);
    }
}
