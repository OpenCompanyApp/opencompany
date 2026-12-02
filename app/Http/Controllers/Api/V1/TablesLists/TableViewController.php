<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\ViewRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\ViewResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

final class TableViewController extends AreaController
{
    public function index(CursorRequest $request, string $workspace, string $table): CursorResourceCollection
    {
        $this->authorizeRead($request);

        return $this->page($request, TableController::find($table)->views()->getQuery(), ViewResource::class, ['created_at' => 'asc', 'id' => 'asc'], uuid: true);
    }

    public function show(EmptyRequest $request, string $workspace, string $table, string $view): ViewResource
    {
        $this->authorizeRead($request);

        return new ViewResource(TableController::find($table)->views()->findOrFail($view));
    }

    public function store(ViewRequest $request, string $workspace, string $table, ManageTables $tables): JsonResponse
    {
        $record = TableController::find($table);

        $fields = $tables->viewFields($record, $request->validated());

        return app(IdempotentReplay::class)->run($request, fn () => $this->created(new ViewResource($tables->createView($record, $fields))));
    }

    public function update(ViewRequest $request, string $workspace, string $table, string $view, ManageTables $tables): ViewResource
    {
        $parent = TableController::find($table);
        $record = $parent->views()->findOrFail($view);
        $record->update($tables->viewFields($parent, $request->validated()));

        return new ViewResource($record);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $table, string $view): Response
    {
        TableController::find($table)->views()->findOrFail($view)->delete();

        return response()->noContent();
    }
}
