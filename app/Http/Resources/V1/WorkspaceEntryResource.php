<?php

namespace App\Http\Resources\V1;

use App\Models\User;
use App\Models\Workspace;
use Illuminate\Http\Request;

/** Shared result of first setup and invitation acceptance. */
class WorkspaceEntryResource extends V1Resource
{
    public function __construct(User $user, private readonly Workspace $workspace)
    {
        parent::__construct($user);
    }

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'me' => new MeResource($this->resource),
            'workspace' => new WorkspaceSummaryResource($this->workspace),
        ];
    }
}
