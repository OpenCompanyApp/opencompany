<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/** Versioned assignee representation for the workspace lists contract. */
final class AssigneeResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record->name,
            'type' => $record->type,
            'avatar_url' => $record->avatar,
            'agent_type' => $record->agent_type,
            'status' => $record->status,
        ];
    }
}
