<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Http\Api\V1\IdempotentReplay;
use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\ReorderRequest;
use App\Http\Requests\V1\TablesLists\StatusRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\StatusResource;
use App\Models\ListStatus;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Workspace-owned status definitions, including order and replacement on delete. */
final class ListStatusController extends AreaController
{
    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, ListStatus::forWorkspace(), StatusResource::class, ['position' => 'asc', 'id' => 'asc']);
    }

    public function show(EmptyRequest $request, string $workspace, string $status): StatusResource
    {
        $this->authorizeRead($request);

        return new StatusResource(ListStatus::forWorkspace()->findOrFail($status));
    }

    public function store(StatusRequest $request, ManageLists $lists): JsonResponse
    {
        return app(IdempotentReplay::class)->run($request, fn () => $this->created(new StatusResource($lists->createStatus(workspace(), $request->validated()))));
    }

    public function update(StatusRequest $request, string $workspace, string $status, ManageLists $lists): StatusResource
    {
        return new StatusResource($lists->updateStatus(workspace(), ListStatus::forWorkspace()->findOrFail($status), $request->validated()));
    }

    public function destroy(StatusRequest $request, string $workspace, string $status, ManageLists $lists): Response
    {
        $lists->deleteStatus(workspace(), ListStatus::forWorkspace()->findOrFail($status), $request->validated('replacement_status'));

        return response()->noContent();
    }

    public function reorder(ReorderRequest $request, ManageLists $lists): Response
    {
        $lists->reorderStatuses(workspace(), $request->validated('positions'));

        return response()->noContent();
    }
}
