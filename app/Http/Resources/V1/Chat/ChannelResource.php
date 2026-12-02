<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\Channel;
use Illuminate\Http\Request;

/** A channel visible to the caller. Bridge configuration stays server-side. */
class ChannelResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Channel $channel */
        $channel = $this->resource;

        return [
            'id' => (string) $channel->id,
            'name' => $channel->name,
            'type' => $channel->type,
            'description' => $channel->description,
            'external_provider' => $channel->external_provider,
            'members' => ParticipantResource::collection($channel->users),
            'latest_message' => $channel->latestMessage ? new MessagePreviewResource($channel->latestMessage) : null,
        ];
    }
}
