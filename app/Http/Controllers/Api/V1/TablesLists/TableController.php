<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\TableRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\TableResource;
use App\Http\Resources\V1\TablesLists\TableStatsResource;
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
        return $this->created(new TableResource($tables->create(workspace(), $request->validated(), (string) $request->actor()->id)));
    }

    public function update(TableRequest $request, string $workspace, string $table): TableResource
    {
        $record = self::find($table);
        $record->update($request->validated());

        return new TableResource($record);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $table): Response
    {
        self::find($table)->delete();

        return response()->noContent();
    }

    public function duplicate(EmptyRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        return $this->created(new TableResource($tables->duplicate(self::find($table), (string) $request->actor()->id)));
    }
}
