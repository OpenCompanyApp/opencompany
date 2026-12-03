<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\Documents;
use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Domain\Trash\Application\TrashArea;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Api\V1\TrashResponse;
use App\Http\Requests\V1\Docs\CreateDocumentRequest;
use App\Http\Requests\V1\Docs\ListDocumentsRequest;
use App\Http\Requests\V1\Docs\SearchDocumentsRequest;
use App\Http\Requests\V1\Docs\UpdateDocumentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\DocumentResource;
use App\Http\Resources\V1\Docs\DocumentSummaryResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Pagination\Cursor;
use Illuminate\Pagination\CursorPaginator;
use Symfony\Component\HttpKernel\Exception\HttpException;

/** V1 HTTP operations for the document tree; sharing and writes are owned by the domain. */
class DocumentController
{
    public function __construct(private readonly Documents $documents) {}

    public function index(ListDocumentsRequest $request): CursorResourceCollection
    {
        $cursor = $request->documentCursor();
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
        $cursor = Cursor::fromEncoded($request->documentCursor());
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
        $this->documents->resolveCreateReferences($request->actor(), $request->validated());

        return app(IdempotentReplay::class)->run($request, function () use ($request): JsonResponse {
            $created = $this->documents->create($request->actor(), $request->validated());

            return (new DocumentResource($created->load('author')))->response()->setStatusCode(201);
        });
    }

    public function update(UpdateDocumentRequest $request, string $workspace, string $document): JsonResponse
    {
        $actor = $request->actor();
        $data = $request->validated();
        $baseVersion = $request->baseVersion();
        $operation = function () use ($actor, $document, $data, $baseVersion): JsonResponse {
            try {
                $updated = $this->documents->update($actor, $document, $data, $baseVersion);
            } catch (DocumentVersionMismatch $failure) {
                throw new HttpException(
                    $failure->missing ? 428 : 412,
                    $failure->getMessage(),
                    $failure,
                    ['ETag' => '"'.$failure->document->contentVersion().'"'],
                );
            }

            return (new DocumentResource($updated->load('author')))->response();
        };

        if (! ($data['save_version'] ?? false) && ! $request->hasHeader('Idempotency-Key')) {
            return $operation();
        }

        $this->documents->assertUpdateReferences($actor, $document, $data);

        return app(IdempotentReplay::class)->run($request, $operation, [
            'document' => $data, 'if_match' => $baseVersion,
        ]);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $document, TrashResponse $trash): Response|JsonResponse
    {
        return $trash->run($request, TrashArea::Documents, $document);
    }

    public function restore(EmptyRequest $request, string $workspace, string $document): DocumentResource
    {
        return new DocumentResource($this->documents->restore($request->actor(), $document)->load('author'));
    }
}
