<?php

namespace App\Http\Resources\V1\Docs;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\DocumentAttachment;
use Illuminate\Http\Request;

/** Attachment metadata with a workspace-authorized cookie download path. */
class DocumentAttachmentResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DocumentAttachment $attachment */
        $attachment = $this->resource;

        return [
            'id' => (string) $attachment->id,
            'document_id' => (string) $attachment->document_id,
            'name' => $attachment->original_name,
            'mime_type' => $attachment->mime_type,
            'size_bytes' => (int) $attachment->size,
            'download_url' => route('api.v1.docs.attachments.download', [
                'workspace' => workspace()->id,
                'document' => $attachment->document_id,
                'attachment' => $attachment->id,
            ], absolute: false),
            'uploaded_by' => $attachment->uploadedBy === null ? null : new ActorResource($attachment->uploadedBy),
            'created_at' => self::timestamp($attachment->created_at),
        ];
    }
}
