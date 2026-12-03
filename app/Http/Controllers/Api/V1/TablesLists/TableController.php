<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Trash\Application\DefinitionTrash;
use App\Domain\Trash\Application\PurgeArea;
use App\Domain\Trash\Application\TrashArea;
use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Api\V1\PurgeResponse;
use App\Http\Api\V1\TrashResponse;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\TableRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\TableResource;
use App\Http\Resources\V1\TablesLists\TableStatsResource;
use App\Http\Resources\V1\Trash\TrashEntryResource;
use App\Models\DataTable;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

final class TableController extends AreaController
{
    /** Resolve UUIDs through the path workspace before any child lookup. */
    public static function find(string $table): DataTable
    {
        abort_unless(Str::isUuid($table), 404);

        return DataTable::forWorkspace()->findOrFail($table);
    }

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, DataTable::forWorkspace(), TableResource::class, ['created_at' => 'desc', 'id' => 'desc'], uuid: true);
    }

    public function stats(CursorRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, DataTable::forWorkspace()->withCount(['columns', 'rows']), TableStatsResource::class, ['created_at' => 'desc', 'id' => 'desc'], uuid: true);
    }

    public function show(EmptyRequest $request, string $workspace, string $table): TableResource
    {
        $this->authorizeRead($request);

        return new TableResource(self::find($table));
    }

    public function store(TableRequest $request, ManageTables $tables): JsonResponse
    {
        return app(IdempotentReplay::class)->run($request, fn () => $this->created(new TableResource($tables->create(workspace(), $request->validated(), (string) $request->actor()->id))));
    }

    public function update(TableRequest $request, string $workspace, string $table): TableResource
    {
        $record = self::find($table);
        $record->update($request->validated());

        return new TableResource($record);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $table, TrashResponse $trash): Response|JsonResponse
    {
        return $trash->run($request, TrashArea::Tables, $table);
    }

    public function trash(CursorRequest $request, DefinitionTrash $trash): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $trash->query(workspace(), DataTable::class)->orderBy('id')
            ->with(TrashEntryResource::approvalRelation(workspace()))
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, TrashEntryResource::class);
    }

    public function restore(EmptyRequest $request, string $workspace, string $table, DefinitionTrash $trash): Response
    {
        $trash->mutate($request->actor(), workspace(), DataTable::class, $table, 'restore');

        return response()->noContent();
    }

    public function purge(EmptyRequest $request, string $workspace, string $table, PurgeResponse $purge): Response|JsonResponse
    {
        return $purge->run($request, PurgeArea::Tables, $table);
    }

    public function duplicate(EmptyRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        $record = self::find($table);

        return app(IdempotentReplay::class)->run($request, fn () => $this->created(new TableResource($tables->duplicate($record, (string) $request->actor()->id))));
    }
}
