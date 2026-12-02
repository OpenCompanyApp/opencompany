<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\Tables\ManageTables;
use App\Http\Controllers\Controller;
use App\Models\DataTable;
use App\Models\DataTableColumn;
use Illuminate\Http\Request;

class DataTableColumnController extends Controller
{
    /**
     * @return \Illuminate\Database\Eloquent\Collection<int, DataTableColumn>
     */
    public function index(string $tableId): \Illuminate\Database\Eloquent\Collection
    {
        DataTable::forWorkspace()->findOrFail($tableId);

        return DataTableColumn::where('table_id', $tableId)
            ->orderBy('order')
            ->get();
    }

    public function store(Request $request, string $tableId): DataTableColumn
    {
        $table = DataTable::forWorkspace()->findOrFail($tableId);

        $request->validate([
            'name' => 'required|string|max:255',
            'type' => 'required|in:text,number,date,select,multiselect,checkbox,url,email,user,attachment',
        ]);

        return app(ManageTables::class)->addColumn($table, $request->only(['name', 'type', 'options', 'required']));
    }

    public function update(Request $request, string $tableId, string $columnId): DataTableColumn
    {
        DataTable::forWorkspace()->findOrFail($tableId);

        $column = DataTableColumn::where('table_id', $tableId)
            ->findOrFail($columnId);

        $data = [];

        if ($request->has('name')) {
            $data['name'] = $request->input('name');
        }
        if ($request->has('type')) {
            $data['type'] = $request->input('type');
        }
        if ($request->has('options')) {
            $data['options'] = $request->input('options');
        }
        if ($request->has('order')) {
            $data['order'] = $request->input('order');
        }
        if ($request->has('required')) {
            $data['required'] = $request->input('required');
        }

        $column->update($data);

        return $column;
    }

    public function destroy(string $tableId, string $columnId): \Illuminate\Http\JsonResponse
    {
        DataTable::forWorkspace()->findOrFail($tableId);

        DataTableColumn::where('table_id', $tableId)
            ->findOrFail($columnId)
            ->delete();

        return response()->json(['success' => true]);
    }

    public function reorder(Request $request, string $tableId): \Illuminate\Http\JsonResponse
    {
        $table = DataTable::forWorkspace()->findOrFail($tableId);
        $request->validate([
            'columnOrders' => 'required|array',
            'columnOrders.*.id' => 'required|string',
            'columnOrders.*.order' => 'required|integer',
        ]);
        $positions = array_map(fn (array $order): array => ['id' => $order['id'], 'position' => $order['order']], $request->input('columnOrders'));
        app(ManageTables::class)->reorderColumns($table, $positions, strict: false);

        return response()->json(['success' => true]);
    }
}
