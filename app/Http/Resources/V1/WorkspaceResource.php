<?php

namespace App\Http\Resources\V1;

use App\Models\Workspace;
use Illuminate\Http\Request;

/** Workspace details available only after resolving an authorized tenant. */
class WorkspaceResource extends WorkspaceSummaryResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Workspace $workspace */
        $workspace = $this->resource;

        return [
            ...parent::toArray($request),
            'owner_id' => $workspace->owner_id === null ? null : (string) $workspace->owner_id,
            'preset' => $workspace->effectiveGovernancePreset(),
            'created_at' => self::timestamp($workspace->created_at),
        ];
    }
}
