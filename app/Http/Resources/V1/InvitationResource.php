<?php

namespace App\Http\Resources\V1;

use App\Domain\Collaboration\Application\WorkspaceInvitations;
use App\Models\User;
use App\Models\WorkspaceInvitation;
use Illuminate\Http\Request;

/** Token lookup projection. Membership acceptance and the token itself stay outside this response. */
class InvitationResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var WorkspaceInvitation $invitation */
        $invitation = $this->resource;
        /** @var User $inviter */
        $inviter = $invitation->inviter;

        return [
            'workspace' => new WorkspaceSummaryResource($invitation->workspace),
            'inviter' => ['id' => (string) $inviter->id, 'name' => $inviter->name],
            'email' => $invitation->email,
            'role' => $invitation->role,
            'expires_at' => self::timestamp(WorkspaceInvitations::expiresAt($invitation)),
        ];
    }
}
