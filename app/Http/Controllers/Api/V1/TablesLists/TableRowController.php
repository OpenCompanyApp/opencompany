<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Trash\Application\TrashArea;
use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Api\V1\TrashResponse;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\BulkRowsRequest;
use App\Http\Requests\V1\TablesLists\RowListRequest;
use App\Http\Requests\V1\TablesLists\RowRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\RowBatchResource;
use App\Http\Resources\V1\TablesLists\RowResource;
use App\Models\DataTableRow;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

final class TableRowController extends AreaController
{
    public function index(RowListRequest $request, string $workspace, string $table): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $rows = TableController::find($table)->rows()->getQuery();
        if ($request->validated('state') === 'trashed') {
            $rows->onlyTrashed();
        }
        if (($search = $request->validated('search')) !== null) {
            // Search literal text across JSON cell data on both supported SQL engines.
            $needle = '%'.strtr(mb_strtolower($search), ['!' => '!!', '%' => '!%', '_' => '!_']).'%';
            $rows->whereRaw("lower(cast(data as text)) like ? escape '!'", [$needle]);
        }

        return $this->page($request, $rows, RowResource::class, ['created_at' => 'desc', 'id' => 'desc'], uuid: true);
    }

    public function show(EmptyRequest $request, string $workspace, string $table, string $row): RowResource
    {
        $this->authorizeRead($request);

        return new RowResource(TableController::find($table)->rows()->findOrFail($row));
    }

    public function store(RowRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        $record = TableController::find($table);
        $data = [$request->validated('data')];
        $tables->assertRowReferences($record, $data);

        return app(IdempotentReplay::class)->run($request, function () use ($record, $data, $request, $tables): JsonResponse {
            $rows = $tables->addRows($record, $data, (string) $request->actor()->id, strict: true);

            return $this->created(new RowResource($rows->first()));
        });
    }

    public function update(RowRequest $request, string $workspace, string $table, string $row, ManageTables $tables): RowResource
    {
        $record = TableController::find($table)->rows()->findOrFail($row);

        return new RowResource($tables->updateRow($record, $request->validated('data'), ! $request->validated('replace', false), strict: true));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $table, string $row, TrashResponse $trash): Response|JsonResponse
    {
        return $trash->run($request, TrashArea::TableRows, $row, $table);
    }

    public function restore(EmptyRequest $request, string $workspace, string $table, string $row): RowResource
    {
        /** @var DataTableRow $record */
        $record = TableController::find($table)->rows()->onlyTrashed()->findOrFail($row);
        $record->restore();

        return new RowResource($record);
    }

    public function bulkCreate(BulkRowsRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        $record = TableController::find($table);
        $data = array_column($request->validated('rows'), 'data');
        $tables->assertRowReferences($record, $data);

        return app(IdempotentReplay::class)->run($request, function () use ($record, $data, $request, $tables): JsonResponse {
            $rows = $tables->addRows($record, $data, (string) $request->actor()->id, strict: true);

            return $this->created(new RowBatchResource($rows));
        });
    }

    public function bulkDelete(BulkRowsRequest $request, string $workspace, string $table, ManageTables $tables): Response
    {
        $tables->trashRows(TableController::find($table), $request->validated('row_ids'));

        return response()->noContent();
    }
}
