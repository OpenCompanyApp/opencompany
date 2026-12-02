<?php

namespace App\Domain\Collaboration\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceInvitation;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Issues and revokes directed membership invitations. WorkspaceInvitations owns redemption. */
class ManageWorkspaceInvitations
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    /** @return Builder<WorkspaceInvitation> */
    public function pending(Workspace $workspace): Builder
    {
        return WorkspaceInvitation::query()->where('workspace_id', $workspace->id)->whereNull('accepted_at');
    }

    /** Check every issuance attempt, including requests replayed by the HTTP layer. */
    public function authorizeIssuance(User $actor, Workspace $workspace, string $role): void
    {
        $this->authorization->authorize($actor, 'member.invite', $workspace, ['role' => $role], workspace: $workspace);
    }

    /** Issues a shareable link after authorization. The token must never enter the audit ledger. */
    public function issue(User $actor, Workspace $workspace, string $email, string $role): WorkspaceInvitation
    {
        $email = strtolower($email);

        return DB::transaction(function () use ($actor, $workspace, $email, $role): WorkspaceInvitation {
            Workspace::query()->lockForUpdate()->findOrFail($workspace->id);
            if ($workspace->members()->whereRaw('LOWER(users.email) = ?', [$email])->exists()) {
                throw new ConflictHttpException('User is already a member.');
            }
            if ($this->pending($workspace)->whereRaw('LOWER(email) = ?', [$email])->where('created_at', '>', now()->subDays(7))->exists()) {
                throw new ConflictHttpException('An invitation is already pending for this email.');
            }

            $invitation = WorkspaceInvitation::query()->create([
                'workspace_id' => $workspace->id,
                'email' => $email,
                'role' => $role,
                'token' => Str::random(64),
                'inviter_id' => $actor->id,
            ]);
            $this->authorization->recordChange($actor, $workspace, 'member.invitation.issue', ['type' => 'invitation', 'id' => $invitation->id], [
                'role' => $role,
            ]);

            return $invitation;
        });
    }

    /** Only an unaccepted invitation can be revoked, including an expired one. */
    public function revoke(User $actor, Workspace $workspace, string $id): void
    {
        $invitation = $this->pending($workspace)->findOrFail($id);
        $this->authorization->authorize($actor, 'member.invite', $workspace, ['role' => $invitation->role], workspace: $workspace);
        DB::transaction(function () use ($actor, $workspace, $id): void {
            // A concurrent acceptance locks the same row. Its accepted invitation cannot be revoked.
            $invitation = $this->pending($workspace)->lockForUpdate()->findOrFail($id);
            $invitation->delete();
            $this->authorization->recordChange($actor, $workspace, 'member.invitation.revoke', ['type' => 'invitation', 'id' => $id]);
        });
    }
}
