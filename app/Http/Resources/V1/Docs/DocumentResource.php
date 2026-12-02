<?php

namespace App\Http\Resources\V1\Docs;

use App\Models\Document;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Full editable document with the content format and VFS-compatible token. */
class DocumentResource extends DocumentSummaryResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Document $document */
        $document = $this->resource;

        return parent::toArray($request) + [
            'content' => $document->content,
            'content_format' => $document->content_format ?? 'markdown',
            'version' => $document->contentVersion(),
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        parent::withResponse($request, $response);
        $response->setEtag($this->resource->contentVersion());
    }
}
