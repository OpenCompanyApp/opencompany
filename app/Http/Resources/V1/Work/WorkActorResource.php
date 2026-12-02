<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\ActorResource;
use App\Models\User;
use Illuminate\Http\Request;

/** Public identity fields used by work lists and detail pages. */
class WorkActorResource extends ActorResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $row */
        $row = $this->resource;

        return [
            ...parent::toArray($request),
            'agent_type' => self::agentType($row->agent_type),
            'status' => $row->status,
        ];
    }
}
