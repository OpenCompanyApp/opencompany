<?php

namespace App\Domain\Agents\Application;

use App\Agents\Tools\ToolRegistry;
use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\AgentPermission;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/** Replaces one grant collection atomically with its authorization ledger entry. */
class ReplaceAgentGrants
{
    public function __construct(
        private AuthorizationService $authorization,
        private ToolRegistry $tools,
        private AgentGrantTargets $targets,
    ) {}

    /**
     * Integration grants are an allowlist over the effective catalog. The
     * other scopes are sparse and retain their existing empty-set semantics.
     *
     * @param list<string>|list<array{scope_key: string, permission: string, requires_approval: bool}> $items
     */
    public function handle(Workspace $workspace, User $actor, string $agentId, string $scope, array $items, bool $verifyTargets = false): User
    {
        $result = DB::transaction(function () use ($workspace, $actor, $agentId, $scope, $items, $verifyTargets): User|AuthorizationDenied {
            // The same lock serializes replacements and deletion of the agent.
            $agent = $workspace->agents()->lockForUpdate()->findOrFail($agentId);
            try {
                $this->authorization->authorize($actor, 'agent.update_grants', $agent, workspace: $workspace);
            } catch (AuthorizationDenied $denied) {
                // Keep the denied decision in the ledger as no grants have changed.
                return $denied;
            }
            if ($verifyTargets) {
                $this->targets->validate($workspace, $scope, array_values(array_filter($items, 'is_string')), $this->tools);
            }
            $before = $this->snapshot($agentId, $scope);
            AgentPermission::forAgent($agentId)->where('scope_type', $scope)->delete();

            if ($scope === 'integration') {
                $items = array_map(fn (string $app) => [
                    'scope_key' => $app,
                    'permission' => in_array($app, $items, true) ? 'allow' : 'deny',
                    'requires_approval' => false,
                ], $this->tools->getEffectiveIntegrationApps());
            }

            foreach ($items as $item) {
                AgentPermission::create([
                    'id' => (string) Str::uuid(),
                    'agent_id' => $agentId,
                    'scope_type' => $scope,
                    ...((is_string($item)) ? ['scope_key' => $item, 'permission' => 'allow', 'requires_approval' => false] : $item),
                ]);
            }

            $this->authorization->recordChange($actor, $workspace, 'agent.grants.replace', ['type' => 'agent', 'id' => $agentId], [
                'scope_type' => $scope,
                'before' => $before,
                'after' => $this->snapshot($agentId, $scope),
            ]);

            return $agent;
        });
        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }

        return $result;
    }

    /** @return list<string> Sorted keys, effects and approval flags for the audit ledger. */
    private function snapshot(string $agentId, string $scope): array
    {
        return AgentPermission::forAgent($agentId)->where('scope_type', $scope)->get()
            ->map(fn (AgentPermission $row) => $row->scope_key.':'.$row->permission.($row->requires_approval ? ':approval' : ''))
            ->sort()->values()->all();
    }
}
