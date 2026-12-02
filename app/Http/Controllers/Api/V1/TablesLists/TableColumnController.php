<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\ColumnRequest;
use App\Http\Requests\V1\TablesLists\ReorderRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\ColumnResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

final class TableColumnController extends AreaController
{
    public function index(CursorRequest $request, string $workspace, string $table): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, TableController::find($table)->columns()->reorder()->getQuery(), ColumnResource::class, ['order' => 'asc', 'id' => 'asc'], uuid: true);
    }

    public function show(EmptyRequest $request, string $workspace, string $table, string $column): ColumnResource
    {
        $this->authorizeRead($request);

        return new ColumnResource(TableController::find($table)->columns()->findOrFail($column));
    }

    public function store(ColumnRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        $record = TableController::find($table);

        return app(IdempotentReplay::class)->run($request, fn () => $this->created(new ColumnResource($tables->addColumn($record, $request->validated()))));
    }

    public function update(ColumnRequest $request, string $workspace, string $table, string $column): ColumnResource
    {
        $record = TableController::find($table)->columns()->findOrFail($column);
        $record->update($request->validated());

        return new ColumnResource($record);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $table, string $column): Response
    {
        TableController::find($table)->columns()->findOrFail($column)->delete();

        return response()->noContent();
    }

    public function reorder(ReorderRequest $request, string $workspace, string $table, ManageTables $tables): Response
    {
        $tables->reorderColumns(TableController::find($table), $request->validated('positions'));

        return response()->noContent();
    }
}
