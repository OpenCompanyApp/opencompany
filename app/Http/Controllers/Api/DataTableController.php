<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\Tables\ManageTables;
use App\Domain\Work\Application\Tables\TransferTableRows;
use App\Http\Controllers\Controller;
use App\Models\DataTable;
use App\Domain\Trash\Application\DefinitionTrash;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\StreamedResponse;

class DataTableController extends Controller
{
    /**
     * @return Collection<int, DataTable>
     */
    public function index(): Collection
    {
        return DataTable::forWorkspace()->with(['creator', 'columns'])
            ->withCount('rows')
            ->orderBy('created_at', 'desc')
            ->get();
    }

    public function show(string $id): DataTable
    {
        return DataTable::forWorkspace()->with(['creator', 'columns', 'views'])
            ->withCount('rows')
            ->findOrFail($id);
    }

    public function store(Request $request): DataTable
    {
        $request->validate(['name' => 'required|string|max:255']);
        $table = app(ManageTables::class)->create(workspace(), $request->only(['name', 'description', 'icon', 'columns']), $request->input('createdBy', auth()->id()));

        return $table->load(['creator', 'columns']);
    }

    public function update(Request $request, string $id): DataTable
    {
        $table = DataTable::forWorkspace()->findOrFail($id);

        $data = [];

        if ($request->has('name')) {
            $data['name'] = $request->input('name');
        }
        if ($request->has('description')) {
            $data['description'] = $request->input('description');
        }
        if ($request->has('icon')) {
            $data['icon'] = $request->input('icon');
        }

        $table->update($data);

        return $table->load(['creator', 'columns']);
    }

    public function destroy(Request $request, string $id, DefinitionTrash $trash): JsonResponse
    {
        $trash->mutate($request->user(), workspace(), DataTable::class, $id, 'delete');

        return response()->json(['success' => true]);
    }

    /**
     * Export a workspace-scoped table as JSON or CSV.
     *
     * The export reads only table-owned columns and rows, preserving the
     * workspace boundary enforced by the initial table lookup.
     */
    public function export(Request $request, string $id): StreamedResponse|JsonResponse
    {
        $format = $request->string('format', 'json')->toString();
        $table = DataTable::forWorkspace()->findOrFail($id);

        if ($format === 'json') {
            $table->load(['columns', 'rows']);

            return response()->json([
                'table' => $table,
                'columns' => $table->columns,
                'rows' => $table->rows,
            ]);
        }

        abort_unless($format === 'csv', 422, 'Unsupported export format.');

        return response()->streamDownload(
            fn () => app(TransferTableRows::class)->writeCsv($table),
            $table->name.'.csv',
            ['Content-Type' => 'text/csv'],
        );
    }

    /**
     * Import rows from CSV or JSON into an existing table.
     */
    public function import(Request $request, string $id): JsonResponse
    {
        $request->validate([
            'file' => 'required|file',
            'format' => 'required|string|in:csv,json',
        ]);

        $table = DataTable::forWorkspace()->findOrFail($id);
        $cells = app(TransferTableRows::class)->read($table, $request->file('file'), $request->string('format')->toString());
        $rows = app(ManageTables::class)->addRows($table, $cells, (string) auth()->id());

        return response()->json(['rows' => $rows]);
    }

    /**
     * Duplicate a table, including columns, views, and row data.
     */
    public function duplicate(string $id): DataTable
    {
        $source = DataTable::forWorkspace()->findOrFail($id);
        $table = app(ManageTables::class)->duplicate($source, (string) auth()->id());

        return $table->load(['creator', 'columns', 'views'])->loadCount('rows');
    }
}
