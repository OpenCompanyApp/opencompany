<?php

namespace App\Http\Resources\V1;

use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Http\Request;

/** Uses the same effective owner role as the authorization engine. */
class MembershipResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var WorkspaceMember $membership */
        $membership = $this->resource;
        /** @var Workspace $workspace */
        $workspace = $membership->workspace;

        return [
            'workspace' => new WorkspaceSummaryResource($workspace),
            'role' => $workspace->owner_id === $membership->user_id ? 'owner' : $membership->role,
        ];
    }
}
