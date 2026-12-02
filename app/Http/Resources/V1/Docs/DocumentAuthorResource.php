<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\V1Resource;
use App\Models\User;
use Illuminate\Http\Request;

/** Public author presentation for an already authorized document or child resource. */
class DocumentAuthorResource extends V1Resource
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
            'avatar_url' => $user->avatar,
        ];
    }
}
