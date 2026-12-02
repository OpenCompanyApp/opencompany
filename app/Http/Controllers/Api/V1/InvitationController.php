<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Collaboration\Application\WorkspaceInvitations;
use App\Http\Requests\V1\AcceptInvitationRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\InvitationResource;
use App\Http\Resources\V1\WorkspaceEntryResource;
use App\Models\User;

/** Token lookup and acceptance without selecting a session workspace. */
class InvitationController
{
    public function show(EmptyRequest $request, string $token, WorkspaceInvitations $invitations): InvitationResource
    {
        return new InvitationResource($invitations->findActive($token));
    }

    public function accept(
        AcceptInvitationRequest $request, string $token, WorkspaceInvitations $invitations, AccountSessions $sessions,
    ): WorkspaceEntryResource {
        /** @var User|null $actor */
        $actor = $request->user('sanctum');
        [$user, $invitation] = $invitations->accept($token, $actor, $request->validated());

        if ($actor === null) {
            $sessions->start($request, $user);
        }

        return new WorkspaceEntryResource($user, $invitation->workspace);
    }
}
