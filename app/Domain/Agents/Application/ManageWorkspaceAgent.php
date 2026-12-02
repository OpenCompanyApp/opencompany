<?php

namespace App\Domain\Agents\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;
use InvalidArgumentException;

/** Applies the same lifecycle and management decisions for both HTTP surfaces. */
class ManageWorkspaceAgent
{
    public function __construct(
        private AuthorizationService $authorization,
        private CreateAgent $create,
        private UpdateAgentProfile $update,
        private DeleteAgent $delete,
    ) {}

    /** Resolve an agent within the explicit workspace before any profile decision. */
    public function find(Workspace $workspace, string $id): User
    {
        return $workspace->agents()->findOrFail($id);
    }

    /** Agents and human members share the same reporting hierarchy. */
    public function hasParticipant(Workspace $workspace, string $id): bool
    {
        return $workspace->agents()->whereKey($id)->exists()
            || $workspace->members()->where('users.id', $id)->exists();
    }

    /** Provision the identity and collaboration surfaces after checking the chosen manager. */
    public function create(Workspace $workspace, User $actor, CreateAgentInput $input): User
    {
        if ($input->managerId !== null && ! $this->hasParticipant($workspace, $input->managerId)) {
            throw new InvalidArgumentException('The manager must belong to this workspace.');
        }

        $this->authorization->authorize($actor, 'agent.create', $workspace, ['manager_id' => $input->managerId]);

        return $this->create->handle($workspace, $actor, $input);
    }

    /**
     * Serialize profile, manager and ledger changes on the agent row. Manager
     * reassignment always gets its own authorization decision.
     *
     * @param array<string, mixed> $changes
     */
    public function update(Workspace $workspace, User $actor, string $id, array $changes): User
    {
        return DB::transaction(function () use ($workspace, $actor, $id, $changes): User {
            $agent = $workspace->agents()->lockForUpdate()->findOrFail($id);
            $this->authorization->authorize($actor, 'agent.update', $agent, workspace: $workspace);
            $previous = $agent->manager_id;
            $reassigning = array_key_exists('managerId', $changes) && $previous !== $changes['managerId'];
            if ($reassigning) {
                $next = $changes['managerId'];
                $this->authorization->authorize($actor, 'agent.reassign_manager', $agent, ['new_manager_id' => $next], workspace: $workspace);
                if ($next !== null && ($next === $id || ! $this->hasParticipant($workspace, $next))) {
                    throw new InvalidArgumentException('The manager must be another member or agent of this workspace.');
                }
            }

            $updated = $this->update->handle($workspace, $agent, $changes);
            if ($reassigning) {
                $this->authorization->recordChange($actor, $workspace, 'agent.manager.reassign', ['type' => 'agent', 'id' => $id], [
                    'before' => $previous,
                    'after' => $updated->manager_id,
                ]);
            }

            return $updated;
        });
    }

    /** Delete the authorized agent and its system document tree. */
    public function delete(Workspace $workspace, User $actor, string $id): void
    {
        DB::transaction(function () use ($workspace, $actor, $id): void {
            $agent = $workspace->agents()->lockForUpdate()->findOrFail($id);
            $this->authorization->authorize($actor, 'agent.delete', $agent, workspace: $workspace);
            $this->delete->handle($agent);
        });
    }
}
