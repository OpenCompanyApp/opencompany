<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Human membership and display identity within the resolved workspace. */
class MemberResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $member = $this->resource;

        return [
            'id' => (string) $member->id,
            'user_id' => (string) $member->user_id,
            'name' => $member->user->name,
            'email' => $member->user->email,
            'avatar' => $member->user->avatar,
            'role' => (string) workspace()->owner_id === (string) $member->user_id ? 'owner' : $member->role,
        ];
    }
}
