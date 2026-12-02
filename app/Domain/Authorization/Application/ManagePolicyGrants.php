<?php

namespace App\Domain\Authorization\Application;

use App\Models\AgentRunRecord;
use App\Models\PolicyGrant;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;

/** Manages human-issued, exact-match grants. PolicyGrantService owns runtime matching and consumption. */
class ManagePolicyGrants
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    /** Resolve the target in the authorized tenant before revealing its grants. */
    public function agent(Workspace $workspace, string $id): User
    {
        return User::query()->where('type', 'agent')->where('workspace_id', $workspace->id)->findOrFail($id);
    }

    /** @return Builder<PolicyGrant> */
    public function query(Workspace $workspace, User $agent): Builder
    {
        return PolicyGrant::forWorkspace($workspace)->where('agent_id', $agent->id);
    }

    /**
     * Check the actor and scoped targets before creation or a receipt replay.
     *
     * @param  array<string, mixed>  $data  Validated grant scope and target fields.
     */
    public function authorizeIssuance(User $actor, Workspace $workspace, User $agent, array $data): void
    {
        $this->authorization->authorize($actor, 'agent.update_grants', $agent, workspace: $workspace);
        $scope = $data['scope'];
        if ($scope === 'run') {
            AgentRunRecord::forWorkspace($workspace)->where('agent_id', $agent->id)->findOrFail($data['run_id']);
        }
        if ($scope === 'task') {
            Task::forWorkspace($workspace)->findOrFail($data['task_id']);
        }
    }

    /**
     * Issue an authorized exception and audit its target. Approval resolution
     * passes the trusted pin and approval ID; admin-issued grants are tool-wide.
     *
     * @param  array<string, mixed>  $data  Validated grant scope and target fields.
     */
    public function issue(
        User $actor,
        Workspace $workspace,
        User $agent,
        array $data,
        ?string $exactCall = null,
        ?string $approvalId = null,
    ): PolicyGrant {
        $scope = $data['scope'];

        return DB::transaction(function () use ($actor, $workspace, $agent, $data, $scope, $exactCall, $approvalId): PolicyGrant {
            $grant = PolicyGrant::create([
                'workspace_id' => $workspace->id,
                'agent_id' => $agent->id,
                'tool_slug' => $data['tool_slug'],
                'scope' => $scope,
                'exact_call' => $exactCall,
                'run_id' => $scope === 'run' ? $data['run_id'] : null,
                'task_id' => $scope === 'task' ? $data['task_id'] : null,
                'expires_at' => $scope === 'until' ? $data['expires_at'] : null,
                'granted_by_id' => $actor->id,
                'reason' => $data['reason'] ?? null,
            ]);
            $this->authorization->recordChange($actor, $workspace, 'policy_grant.issue', ['type' => 'policy_grant', 'id' => $grant->id], [
                'agent_id' => (string) $agent->id,
                'tool_slug' => $grant->tool_slug,
                'scope' => $scope,
                ...($approvalId !== null ? ['approval_id' => $approvalId] : []),
            ]);

            return $grant;
        });
    }

    /** Revocation leaves the grant available to audit, with a stable first revocation time. */
    public function revoke(User $actor, Workspace $workspace, User $agent, string $id): void
    {
        $this->query($workspace, $agent)->findOrFail($id);
        $this->authorization->authorize($actor, 'agent.update_grants', $agent, workspace: $workspace);

        DB::transaction(function () use ($actor, $workspace, $agent, $id): void {
            $changed = $this->query($workspace, $agent)->whereKey($id)->whereNull('revoked_at')->update(['revoked_at' => now()]);
            if ($changed) {
                $this->authorization->recordChange($actor, $workspace, 'policy_grant.revoke', ['type' => 'policy_grant', 'id' => $id]);
            }
        });
    }
}
