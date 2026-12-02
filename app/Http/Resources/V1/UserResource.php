<?php

namespace App\Http\Resources\V1;

use App\Models\User;
use Illuminate\Http\Request;

/** Public account representation. Model aliases and credentials stay outside the API. */
class UserResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var User $user */
        $user = $this->resource;

        return [
            'id' => (string) $user->id,
            'type' => $user->type,
            'name' => $user->name,
            'email' => $user->email,
            'avatar_url' => $user->avatar,
            'email_verified_at' => self::timestamp($user->email_verified_at),
            'created_at' => self::timestamp($user->created_at),
        ];
    }
}
