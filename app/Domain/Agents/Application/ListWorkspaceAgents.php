<?php

namespace App\Domain\Agents\Application;

use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Relations\HasMany;

/** The shared workspace agent roster query. Callers own authorization and pagination. */
class ListWorkspaceAgents
{
    /** @return HasMany<User, Workspace> */
    public function query(Workspace $workspace): HasMany
    {
        // Name is the display order. The string ID breaks ties for cursor pagination.
        return $workspace->agents()->orderBy('name')->orderBy('id');
    }
}
