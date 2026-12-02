<?php

namespace App\Http\Resources\V1\Docs;

use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Returns the current authorized document with a failed precondition. */
class DocumentVersionProblemResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DocumentVersionMismatch $failure */
        $failure = $this->resource;

        return [
            'code' => $failure->missing ? 'precondition_required' : 'precondition_failed',
            'message' => $failure->getMessage(),
            'document' => new DocumentResource($failure->document->load('author')),
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        $response->setStatusCode($this->resource->missing ? 428 : 412);
        $response->setEtag($this->resource->document->contentVersion());
    }
}
