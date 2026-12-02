<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\ActorResource;
use App\Models\User;
use Illuminate\Http\Request;

/** Public chat identity, shared by conversation members and authors. */
class ParticipantResource extends ActorResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $participant */
        $participant = $this->resource;

        return [
            ...parent::toArray($request),
            'agent_type' => self::agentType($participant->agent_type),
            'status' => $participant->status,
            'presence' => $participant->presence,
        ];
    }
}
