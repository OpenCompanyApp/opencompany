<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\ChannelMember;
use Illuminate\Http\Request;

/** The public membership data created by a join or invitation. */
class MembershipResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ChannelMember $membership */
        $membership = $this->resource;

        return ['user_id' => (string) $membership->user_id, 'role' => $membership->role];
    }
}
