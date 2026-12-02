<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\WorkspaceResource;
use Illuminate\Http\Request;

/** Shows the persisted preset override alongside the effective workspace preset. */
class WorkspaceProfileResource extends WorkspaceResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            ...parent::toArray($request),
            'governance_preset' => $this->resource->governance_preset,
        ];
    }
}
