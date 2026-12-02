<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\Documents;
use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Http\Requests\V1\Docs\CreateDocumentRequest;
use App\Http\Requests\V1\Docs\ListDocumentsRequest;
use App\Http\Requests\V1\Docs\SearchDocumentsRequest;
use App\Http\Requests\V1\Docs\UpdateDocumentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\DocumentResource;
use App\Http\Resources\V1\Docs\DocumentSummaryResource;
use App\Http\Resources\V1\Docs\DocumentVersionProblemResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Pagination\Cursor;
use Illuminate\Pagination\CursorPaginator;

/** V1 HTTP operations for the document tree; sharing and writes are owned by the domain. */
class DocumentController
{
    public function __construct(private readonly Documents $documents) {}

    public function index(ListDocumentsRequest $request): CursorResourceCollection
    {
        $cursor = $request->cursor(['id' => self::validId(...)]);
        $page = $this->documents->visibleQuery(
            $request->actor(),
            $request->validated('state') === 'trashed',
            $request->validated('parent_id'),
        )->with('author')->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, DocumentSummaryResource::class);
    }

    /**
     * Search is ranked by the index and bounded at the domain boundary. Page
     * through that ranked result set without reordering it by record ID.
     */
    public function search(SearchDocumentsRequest $request): CursorResourceCollection
    {
        $cursor = Cursor::fromEncoded($request->cursor(['id' => self::validId(...)]));
        $matches = $this->documents->search($request->actor(), $request->validated('query'));
        $backwards = $cursor !== null && $cursor->pointsToPreviousItems();
        if ($backwards) {
            $matches = $matches->reverse()->values();
        }
        if ($cursor !== null) {
            $position = array_search($cursor->parameter('id'), $matches->modelKeys(), strict: true);
            // A reindexed or deleted hit may disappear between requests.
            $matches = $position === false ? $matches->take(0) : $matches->slice($position + 1);
        }

        $items = $matches->take($request->limit() + 1)->load('author');
        $page = new CursorPaginator($items, $request->limit(), $cursor, ['parameters' => ['id']]);

        return new CursorResourceCollection($page, DocumentSummaryResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $document): DocumentResource
    {
        return new DocumentResource($this->documents->authorized($request->actor(), $document)->load('author'));
    }

    public function store(CreateDocumentRequest $request): JsonResponse
    {
        $created = $this->documents->create($request->actor(), $request->validated());

        return (new DocumentResource($created->load('author')))->response()->setStatusCode(201);
    }

    public function update(UpdateDocumentRequest $request, string $workspace, string $document): DocumentResource|DocumentVersionProblemResource
    {
        try {
            $updated = $this->documents->update($request->actor(), $document, $request->validated(), $request->baseVersion());
        } catch (DocumentVersionMismatch $failure) {
            return new DocumentVersionProblemResource($failure);
        }

        return new DocumentResource($updated->load('author'));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $document): Response
    {
        $this->documents->trash($request->actor(), $document);

        return response()->noContent();
    }

    public function restore(EmptyRequest $request, string $workspace, string $document): DocumentResource
    {
        return new DocumentResource($this->documents->restore($request->actor(), $document)->load('author'));
    }

    public static function validId(mixed $id): bool
    {
        return is_string($id) && $id !== '' && strlen($id) <= 255;
    }
}
