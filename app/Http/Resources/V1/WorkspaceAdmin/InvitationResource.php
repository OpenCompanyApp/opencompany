<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Domain\Collaboration\Application\WorkspaceInvitations;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Invitation metadata. The acceptance URL is available only in the issuance response. */
class InvitationResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $invitation = $this->resource;

        return [
            'id' => (string) $invitation->id,
            'email' => $invitation->email,
            'role' => $invitation->role,
            'inviter_id' => (string) $invitation->inviter_id,
            'expires_at' => self::timestamp(WorkspaceInvitations::expiresAt($invitation)),
            'created_at' => self::timestamp($invitation->created_at),
        ];
    }
}
