<?php

namespace App\Domain\Collaboration\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;

/** Reads and changes human memberships within one workspace and records each role change or removal. */
class ManageWorkspaceMembers
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    /** @return Builder<WorkspaceMember> */
    public function query(Workspace $workspace): Builder
    {
        return WorkspaceMember::query()->where('workspace_id', $workspace->id)->with('user');
    }

    /** Authorizes against the membership row. The policy protects the workspace owner. */
    public function updateRole(User $actor, Workspace $workspace, string $id, string $role): WorkspaceMember
    {
        $member = $this->query($workspace)->findOrFail($id);
        $this->authorization->authorize($actor, 'member.update_role', $member, ['role' => $role], workspace: $workspace);

        return DB::transaction(function () use ($actor, $workspace, $id, $role): WorkspaceMember {
            // Lock the updated row so the before/after record reflects the committed transition.
            $member = $this->query($workspace)->lockForUpdate()->findOrFail($id);
            $before = $member->role;
            $member->update(['role' => $role]);
            $this->authorization->recordChange($actor, $workspace, 'member.role.change', ['type' => 'member', 'id' => $id], [
                'user_id' => (string) $member->user_id,
                'before' => $before,
                'after' => $role,
            ]);

            return $member;
        });
    }

    /** Removes only a scoped and authorized membership, with its previous role recorded. */
    public function remove(User $actor, Workspace $workspace, string $id): void
    {
        $member = $this->query($workspace)->findOrFail($id);
        $this->authorization->authorize($actor, 'member.remove', $member, workspace: $workspace);

        DB::transaction(function () use ($actor, $workspace, $id): void {
            $member = $this->query($workspace)->lockForUpdate()->findOrFail($id);
            $member->delete();
            $this->authorization->recordChange($actor, $workspace, 'member.remove', ['type' => 'member', 'id' => $id], [
                'user_id' => (string) $member->user_id,
                'before' => $member->role,
            ]);
        });
    }
}
