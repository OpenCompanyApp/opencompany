<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\Documents;
use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Docs\DocumentCursorRequest;
use App\Http\Requests\V1\Docs\DocumentPreconditionRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\DocumentResource;
use App\Http\Resources\V1\Docs\DocumentVersionResource;
use Illuminate\Http\JsonResponse;
use Symfony\Component\HttpKernel\Exception\HttpException;

/** Reads immutable snapshots or restores their content under a document precondition. */
class DocumentVersionController
{
    public function __construct(private readonly Documents $documents) {}

    public function index(DocumentCursorRequest $request, string $workspace, string $document): CursorResourceCollection
    {
        $cursor = $request->documentCursor([
            'version_number' => fn (mixed $number): bool => is_int($number) && $number > 0,
        ]);
        $page = $this->documents->authorized($request->actor(), $document)->versions()->with('author')
            ->orderByDesc('version_number')->orderByDesc('id')
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, DocumentVersionResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $document, string $version): DocumentVersionResource
    {
        return new DocumentVersionResource(
            $this->documents->authorized($request->actor(), $document)->versions()->with('author')->findOrFail($version),
        );
    }

    public function restore(DocumentPreconditionRequest $request, string $workspace, string $document, string $version): JsonResponse
    {
        $actor = $request->actor();
        $baseVersion = $request->baseVersion();
        $this->documents->authorized($actor, $document, 'document.write')->versions()->findOrFail($version);

        return app(IdempotentReplay::class)->run($request, function () use ($actor, $document, $version, $baseVersion): JsonResponse {
            try {
                $restored = $this->documents->restoreVersion($actor, $document, $version, $baseVersion, guardVersion: true);
            } catch (DocumentVersionMismatch $failure) {
                throw new HttpException(
                    $failure->missing ? 428 : 412,
                    $failure->getMessage(),
                    $failure,
                    ['ETag' => '"'.$failure->document->contentVersion().'"'],
                );
            }

            return (new DocumentResource($restored->load('author')))->response();
        }, ['if_match' => $baseVersion]);
    }
}
