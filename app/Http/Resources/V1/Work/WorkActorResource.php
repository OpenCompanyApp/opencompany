<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/** Public identity fields used by work lists and detail pages. */
class WorkActorResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $row */
        $row = $this->resource;

        return [
            'id' => (string) $row->id,
            'name' => $row->name,
            'avatar' => $row->avatar,
            'type' => $row->type,
            'status' => $row->status,
            'agent_type' => $row->agent_type,
        ];
    }
}
