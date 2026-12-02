<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\DocumentComments;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Docs\CreateCommentRequest;
use App\Http\Requests\V1\Docs\DocumentCursorRequest;
use App\Http\Requests\V1\Docs\UpdateCommentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\DocumentCommentResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** V1 comment operations scoped through the parent document. */
class DocumentCommentController
{
    public function __construct(private readonly DocumentComments $comments) {}

    public function index(DocumentCursorRequest $request, string $workspace, string $document): CursorResourceCollection
    {
        $cursor = $request->documentCursor();
        $page = $this->comments->query($request->actor(), $document)
            ->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, DocumentCommentResource::class);
    }

    public function store(CreateCommentRequest $request, string $workspace, string $document): JsonResponse
    {
        $this->comments->resolveCreateReferences($request->actor(), $document, $request->validated('parent_id'));

        return app(IdempotentReplay::class)->run($request, function () use ($request, $document): JsonResponse {
            $comment = $this->comments->create(
                $request->actor(),
                $document,
                $request->validated('content'),
                $request->validated('parent_id'),
            );

            return (new DocumentCommentResource($comment))->response()->setStatusCode(201);
        });
    }

    public function show(EmptyRequest $request, string $workspace, string $document, string $comment): DocumentCommentResource
    {
        return new DocumentCommentResource($this->comments->query($request->actor(), $document)->findOrFail($comment));
    }

    public function update(UpdateCommentRequest $request, string $workspace, string $document, string $comment): DocumentCommentResource
    {
        return new DocumentCommentResource($this->comments->update($request->actor(), $document, $comment, $request->validated()));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $document, string $comment): Response
    {
        $this->comments->delete($request->actor(), $document, $comment);

        return response()->noContent();
    }
}
