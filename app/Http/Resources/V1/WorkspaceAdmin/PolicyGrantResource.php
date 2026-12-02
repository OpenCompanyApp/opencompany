<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Stable representation of a grant, including consumption and revocation timestamps. */
class PolicyGrantResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $grant = $this->resource;

        return [
            'id' => (string) $grant->id,
            'agent_id' => (string) $grant->agent_id,
            'tool_slug' => $grant->tool_slug,
            'scope' => $grant->scope,
            'run_id' => $grant->run_id,
            'task_id' => $grant->task_id,
            'expires_at' => self::timestamp($grant->expires_at),
            'consumed_at' => self::timestamp($grant->consumed_at),
            'revoked_at' => self::timestamp($grant->revoked_at),
            'granted_by_id' => $grant->granted_by_id,
            'reason' => $grant->reason,
            'created_at' => self::timestamp($grant->created_at),
        ];
    }
}
