<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Trash\Application\TrashArea;
use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Api\V1\TrashResponse;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\ItemListRequest;
use App\Http\Requests\V1\TablesLists\ItemRequest;
use App\Http\Requests\V1\TablesLists\ReorderRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\ItemResource;
use App\Models\ListItem;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Workspace list projects and items share one ordered hierarchy. */
final class ListItemController extends AreaController
{
    public function index(ItemListRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $items = ListItem::forWorkspace()->with('collaboratorPivots');
        if ($request->validated('state') === 'trashed') {
            $items->onlyTrashed();
        }
        if (($kind = $request->validated('kind')) !== null) {
            $items->where('is_folder', $kind === 'project');
        }
        if (($parentId = $request->validated('parent_id')) !== null) {
            ListItem::forWorkspace()->withTrashed()->where('is_folder', true)->findOrFail($parentId);
            $items->where('parent_id', $parentId);
        }

        return $this->page($request, $items, ItemResource::class, ['position' => 'asc', 'id' => 'asc']);
    }

    public function show(EmptyRequest $request, string $workspace, string $item): ItemResource
    {
        $this->authorizeRead($request);

        return new ItemResource(ListItem::forWorkspace()->with('collaboratorPivots')->findOrFail($item));
    }

    public function store(ItemRequest $request, ManageLists $lists): JsonResponse
    {
        $lists->assertItemReferences(workspace(), $request->validated(), $request->actor());

        return app(IdempotentReplay::class)->run($request, function () use ($request, $lists): JsonResponse {
            $record = $lists->createItem(workspace(), $request->validated(), (string) $request->actor()->id, $request->actor());

            return $this->created(new ItemResource($record->load('collaboratorPivots')));
        });
    }

    public function update(ItemRequest $request, string $workspace, string $item, ManageLists $lists): ItemResource
    {
        $record = $lists->updateItem(workspace(), ListItem::forWorkspace()->findOrFail($item), $request->validated(), $request->actor());

        return new ItemResource($record->load('collaboratorPivots'));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $item, TrashResponse $trash): Response|JsonResponse
    {
        return $trash->run($request, TrashArea::ListItems, $item);
    }

    public function restore(EmptyRequest $request, string $workspace, string $item, ManageLists $lists): ItemResource
    {
        return new ItemResource($lists->restoreItem(workspace(), $item)->load('collaboratorPivots'));
    }

    public function reorder(ReorderRequest $request, ManageLists $lists): Response
    {
        $lists->reorderItems(workspace(), $request->validated('positions'));

        return response()->noContent();
    }
}
