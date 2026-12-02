<?php

namespace App\Http\Resources\V1;

use App\Models\User;
use Illuminate\Http\Request;

/** Public identity of an already authorized actor. Account and credential fields stay private. */
class ActorResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $actor */
        $actor = $this->resource;

        return [
            'id' => (string) $actor->id,
            'type' => $actor->type,
            'name' => $actor->name,
            'avatar_url' => $actor->avatar,
        ];
    }

    /** Normalize stored agent kind labels for all public projections. */
    public static function agentType(?string $type): ?string
    {
        return $type === null ? null : str_replace('-', '_', $type);
    }
}
