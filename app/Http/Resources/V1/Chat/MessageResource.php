<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\Message;
use Illuminate\Http\Request;

/** Durable chat message. Runtime and approval internals stay with their owning areas. */
class MessageResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Message $message */
        $message = $this->resource;

        /** @var \DateTimeInterface|null $pinnedAt */
        $pinnedAt = $message->getAttribute('pinned_at');
        $message->attachments->each(fn ($attachment) => $attachment->setRelation('message', $message));

        return [
            'id' => (string) $message->id,
            'channel_id' => (string) $message->channel_id,
            'author' => $message->author ? new ParticipantResource($message->author) : null,
            'content' => $message->content ?? '',
            'created_at' => self::timestamp($message->created_at ?? $message->timestamp),
            'reply_to_id' => $message->reply_to_id,
            'pinned_at' => self::timestamp($pinnedAt),
            'run_id' => $message->agent_run_id,
            'approval_id' => $message->approval_request_id,
            'attachments' => AttachmentResource::collection($message->attachments),
            'reactions' => ReactionResource::collection($message->reactions),
        ];
    }
}
