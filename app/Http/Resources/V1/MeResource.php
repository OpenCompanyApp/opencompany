<?php

namespace App\Http\Resources\V1;

use App\Models\User;
use App\Models\WorkspaceMember;
use Illuminate\Http\Request;

/** Resolves memberships from the current actor, independent of any selected workspace. */
class MeResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $user */
        $user = $this->resource;

        return [
            'user' => new UserResource($user),
            'memberships' => MembershipResource::collection(
                WorkspaceMember::query()->where('user_id', $user->id)->with('workspace')->orderBy('workspace_id')->get(),
            ),
        ];
    }
}
