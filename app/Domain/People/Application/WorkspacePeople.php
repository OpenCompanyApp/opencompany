<?php

namespace App\Domain\People\Application;

use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;

/** Human membership directory. Agent records have their own repository and contract. */
class WorkspacePeople
{
    /** @return Builder<User> */
    public function query(Workspace $workspace): Builder
    {
        return User::query()->where('type', 'human')
            ->whereHas('workspaces', fn ($query) => $query->where('workspaces.id', $workspace->id))
            ->orderBy('name')->orderBy('id');
    }
}
