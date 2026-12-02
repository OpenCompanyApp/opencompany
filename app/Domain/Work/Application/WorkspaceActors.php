<?php

namespace App\Domain\Work\Application;

use App\Models\User;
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
    public function constrain(Builder $query): Builder
    {
        return $query->where(fn ($visible) => $visible
            ->where(fn ($agent) => $agent->where('type', 'agent')->where('workspace_id', workspace()->id))
            ->orWhere(fn ($human) => $human->where('type', 'human')->whereHas(
                'workspaces', fn ($member) => $member->where('workspaces.id', workspace()->id),
            )));
    }
}
