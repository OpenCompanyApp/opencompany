<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\Documents;
use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Http\Requests\V1\Docs\DocumentCursorRequest;
use App\Http\Requests\V1\Docs\DocumentPreconditionRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\DocumentResource;
use App\Http\Resources\V1\Docs\DocumentVersionProblemResource;
use App\Http\Resources\V1\Docs\DocumentVersionResource;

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

    public function restore(DocumentPreconditionRequest $request, string $workspace, string $document, string $version): DocumentResource|DocumentVersionProblemResource
    {
        try {
            $restored = $this->documents->restoreVersion($request->actor(), $document, $version, $request->baseVersion(), guardVersion: true);
        } catch (DocumentVersionMismatch $failure) {
            return new DocumentVersionProblemResource($failure);
        }

        return new DocumentResource($restored->load('author'));
    }
}
