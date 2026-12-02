<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Collaboration\Application\ManageWorkspaceInvitations;
use App\Domain\Collaboration\Application\ManageWorkspaceMembers;
use App\Http\Controllers\Controller;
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

    public function index(): JsonResponse
    {
        $workspace = workspace();

        $members = $workspace->members()
            ->withPivot('role', 'id')
            ->get()
            ->map(fn ($user) => [
                'id' => $user->pivot->id,
                'user_id' => $user->id,
                'name' => $user->name,
                'email' => $user->email,
                'avatar' => $user->avatar,
                'role' => $user->pivot->role,
            ]);

        $invitations = $workspace->invitations()
            ->whereNull('accepted_at')
            ->with('inviter:id,name')
            ->get();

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

        try {
            $invitation = $this->invitations->issue($request->user(), workspace(), $validated['email'], $validated['role'] ?? 'member');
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
