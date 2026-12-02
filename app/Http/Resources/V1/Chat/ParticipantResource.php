<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/** Public chat identity, shared by conversation members and authors. */
class ParticipantResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $participant */
        $participant = $this->resource;

        return [
            'id' => (string) $participant->id,
            'name' => $participant->name,
            'type' => $participant->type,
            'avatar' => $participant->avatar,
            'agent_type' => $participant->agent_type,
            'status' => $participant->status,
            'presence' => $participant->presence,
        ];
    }
}
