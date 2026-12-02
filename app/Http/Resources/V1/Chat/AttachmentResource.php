<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\MessageAttachment;
use Illuminate\Http\Request;

/** Attachment metadata with a channel-scoped download URL for session clients. */
class AttachmentResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var MessageAttachment $attachment */
        $attachment = $this->resource;

        $channel = $attachment->channel_id ?? $attachment->message->channel_id;

        return [
            'id' => (string) $attachment->id,
            'name' => $attachment->original_name,
            'mime_type' => $attachment->mime_type,
            'size_bytes' => (int) $attachment->size,
            'download_url' => route('api.v1.chat.attachments.download', [
                'workspace' => workspace()->id,
                'channel' => $channel,
                'attachment' => $attachment->id,
            ], absolute: false),
        ];
    }
}
