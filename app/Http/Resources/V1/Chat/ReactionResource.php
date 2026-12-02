<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\MessageReaction;
use Illuminate\Http\Request;

/** One reaction and its author ID within a message. */
class ReactionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var MessageReaction $reaction */
        $reaction = $this->resource;

        return [
            'id' => (string) $reaction->id,
            'emoji' => $reaction->emoji,
            'user_id' => (string) $reaction->user_id,
        ];
    }
}
