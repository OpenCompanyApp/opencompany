<?php

namespace App\Domain\Work\Application;

use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;

/** Directory used for work attribution without using a human's stale workspace column. */
class WorkspaceActors
{
    /** @return Builder<User> */
    public function query(): Builder
    {
        return $this->constrain(User::query());
    }

    /**
     * @param  Builder<User>  $query
     * @return Builder<User>
     */
    public function constrain(Builder $query, ?Workspace $workspace = null): Builder
    {
        $workspaceId = ($workspace ?? workspace())->id;

        return $query->where(fn ($visible) => $visible
            ->where(fn ($agent) => $agent->where('type', 'agent')->where('workspace_id', $workspaceId))
            ->orWhere(fn ($human) => $human->where('type', 'human')->whereHas(
                'workspaces', fn ($member) => $member->where('workspaces.id', $workspaceId),
            )));
    }
}
