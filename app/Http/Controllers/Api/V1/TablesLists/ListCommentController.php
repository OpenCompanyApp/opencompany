<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Http\Api\V1\IdempotentReplay;
use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\CommentRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\CommentResource;
use App\Models\ListItem;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Comments inherit visibility and mutation access from the workspace item. */
final class ListCommentController extends AreaController
{
    public function index(CursorRequest $request, string $workspace, string $item): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $comments = ListItem::forWorkspace()->findOrFail($item)->comments()->getQuery();

        return $this->page($request, $comments, CommentResource::class, ['created_at' => 'asc', 'id' => 'asc']);
    }

    public function show(EmptyRequest $request, string $workspace, string $item, string $comment): CommentResource
    {
        $this->authorizeRead($request);

        return new CommentResource(ListItem::forWorkspace()->findOrFail($item)->comments()->findOrFail($comment));
    }

    public function store(CommentRequest $request, string $workspace, string $item, ManageLists $lists): JsonResponse
    {
        $record = ListItem::forWorkspace()->findOrFail($item);
        $lists->assertCommentParent($record, $request->validated('parent_id'));

        return app(IdempotentReplay::class)->run($request, function () use ($request, $record, $lists): JsonResponse {
            $comment = $lists->comment(
                $record, (string) $request->actor()->id,
                $request->validated('content'), $request->validated('parent_id'),
            );

            return $this->created(new CommentResource($comment));
        });
    }

    public function destroy(EmptyRequest $request, string $workspace, string $item, string $comment): Response
    {
        ListItem::forWorkspace()->findOrFail($item)->comments()->findOrFail($comment)->delete();

        return response()->noContent();
    }
}
