<?php

namespace App\Http\Resources\V1\Agents;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/**
 * Canonical agent account and runtime state. Explicit fields keep credentials
 * and the aliases from User::toArray() outside the versioned representation.
 */
class AgentResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $agent */
        $agent = $this->resource;

        return [
            'id' => (string) $agent->id,
            'workspace_id' => (string) $agent->workspace_id,
            'name' => $agent->name,
            'avatar_url' => $agent->avatar,
            'agent_type' => ActorResource::agentType($agent->agent_type),
            'brain' => $agent->brain,
            'status' => $agent->status,
            'presence' => $agent->presence,
            'current_task' => $agent->current_task,
            'manager_id' => $agent->manager_id,
            'docs_folder_id' => $agent->docs_folder_id,
            'is_ephemeral' => (bool) $agent->is_ephemeral,
            'awaiting_approval_id' => $agent->awaiting_approval_id,
            'awaiting_delegation_ids' => $agent->awaiting_delegation_ids ?? [],
            'must_wait_for_approval' => (bool) $agent->must_wait_for_approval,
            'last_seen_at' => self::timestamp($agent->last_seen_at),
            'sleeping_until' => self::timestamp($agent->sleeping_until),
            'sleeping_reason' => $agent->sleeping_reason,
            'bootstrapped_at' => self::timestamp($agent->bootstrapped_at),
            // This backend has no persisted computer binding yet. The driver
            // that introduces one should derive availability here.
            'has_computer' => false,
            'created_at' => self::timestamp($agent->created_at),
        ];
    }
}
