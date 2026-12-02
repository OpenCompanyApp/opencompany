<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\Message;
use Illuminate\Http\Request;

/** Sidebar preview without attachment or approval payloads. */
class MessagePreviewResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Message $messagePreview */
        $messagePreview = $this->resource;

        return [
            'id' => (string) $messagePreview->id,
            'content' => \Illuminate\Support\Str::limit($messagePreview->content ?? '', 2000),
            'author' => $messagePreview->author ? new ParticipantResource($messagePreview->author) : null,
            'created_at' => self::timestamp($messagePreview->created_at ?? $messagePreview->timestamp),
        ];
    }
}
