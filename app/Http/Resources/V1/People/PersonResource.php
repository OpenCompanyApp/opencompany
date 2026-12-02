<?php

namespace App\Http\Resources\V1\People;

use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/** A human teammate visible to members of the selected workspace. */
class PersonResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $person */
        $person = $this->resource;

        return [
            'id' => (string) $person->id,
            'name' => $person->name,
            'email' => $person->email,
            'avatar_url' => $person->avatar,
            'presence' => $person->presence,
            'last_seen_at' => self::timestamp($person->last_seen_at),
            'created_at' => self::timestamp($person->created_at),
        ];
    }
}
