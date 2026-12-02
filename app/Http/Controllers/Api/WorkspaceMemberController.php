<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Collaboration\Application\ManageWorkspaceInvitations;
use App\Domain\Collaboration\Application\ManageWorkspaceMembers;
use App\Http\Controllers\Controller;
use App\Models\User;
use App\Models\WorkspaceInvitation;
use App\Models\WorkspaceMember;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rule;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * Lists workspace members and (behind EnsureWorkspaceAdmin) invites, re-roles
 * and removes them in the active workspace.
 *
 * Roles are validated against WorkspaceMember::ROLES. The `approver` role is
 * a member who may additionally resolve approval requests; the decision itself
 * lives in ApprovalResolutionPolicy, not here. `viewer` is read-only.
 *
 * Authorization: `member.invite`, `member.update_role` and `member.remove`
 * are decided by AuthorizationService (owner protection lives in the engine:
 * the owner is never removed or demoted). Role changes and removals are
 * recorded in the authorization ledger with the before and after role.
 */
class WorkspaceMemberController extends Controller
{
    public function __construct(
        private readonly ManageWorkspaceMembers $members,
        private readonly ManageWorkspaceInvitations $invitations,
    ) {}

    public function index(Request $request): JsonResponse
    {
        $workspace = workspace();
        /** @var User $actor */
        $actor = $request->user();

        $members = $this->members->query($workspace)->get()->map(static function (WorkspaceMember $member): array {
            $user = $member->user;

            return [
                'id' => $member->id,
                'user_id' => $member->user_id,
                'name' => $user->name,
                'email' => $user->email,
                'avatar' => $user->avatar,
                'role' => $member->role,
            ];
        });

        // Legacy admin clients still use the raw invite to share its link. A
        // human roster read must never grant access to pending credentials.
        $invitations = $actor->isWorkspaceAdmin($workspace)
            ? $this->invitations->pending($workspace)->with('inviter:id,name')->get()
            : [];

        return response()->json([
            'members' => $members,
            'invitations' => $invitations,
        ]);
    }

    public function invite(Request $request): JsonResponse
    {
        $validated = $request->validate([
            'email' => 'required|email',
            // Role allow-list is owned by WorkspaceMember::ROLES (admin, approver, member, viewer).
            'role' => ['sometimes', Rule::in(WorkspaceMember::ROLES)],
        ]);

        $role = $validated['role'] ?? 'member';
        $this->invitations->authorizeIssuance($request->user(), workspace(), $role);
        try {
            $invitation = $this->invitations->issue($request->user(), workspace(), $validated['email'], $role);
        } catch (ConflictHttpException $failure) {
            return response()->json(['message' => $failure->getMessage()], 422);
        }

        return response()->json(['invitation' => $invitation], 201);
    }

    public function updateRole(Request $request, string $id): JsonResponse
    {
        $validated = $request->validate([
            'role' => ['required', Rule::in(WorkspaceMember::ROLES)],
        ]);

        try {
            $member = $this->members->updateRole($request->user(), workspace(), $id, $validated['role']);
        } catch (AuthorizationDenied $failure) {
            if ($failure->decision->reasonCode !== 'owner_protected') {
                throw $failure;
            }

            return response()->json(['message' => 'Cannot change the workspace owner\'s role.', 'error' => 'owner_protected'], 422);
        }

        return response()->json(['member' => $member->withoutRelations()]);
    }

    public function remove(Request $request, string $id): JsonResponse
    {
        try {
            $this->members->remove($request->user(), workspace(), $id);
        } catch (AuthorizationDenied $failure) {
            if ($failure->decision->reasonCode !== 'owner_protected') {
                throw $failure;
            }

            return response()->json(['message' => 'Cannot remove the workspace owner.', 'error' => 'owner_protected'], 422);
        }

        return response()->json(null, 204);
    }

    public function resendInvite(string $id): JsonResponse
    {
        $invitation = WorkspaceInvitation::where('workspace_id', workspace()->id)
            ->whereNull('accepted_at')
            ->findOrFail($id);

        // TODO: Re-send invitation email

        return response()->json(['message' => 'Invitation resent.']);
    }

    public function cancelInvite(Request $request, string $id): JsonResponse
    {
        $this->invitations->revoke($request->user(), workspace(), $id);

        return response()->json(null, 204);
    }
}
