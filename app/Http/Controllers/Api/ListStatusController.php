<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\Lists\ManageLists;
use Illuminate\Validation\ValidationException;
use App\Http\Controllers\Controller;
use App\Models\ListStatus;
use Illuminate\Http\Request;

class ListStatusController extends Controller
{
    /**
     * @return \Illuminate\Database\Eloquent\Collection<int, ListStatus>
     */
    public function index(): \Illuminate\Database\Eloquent\Collection
    {
        return ListStatus::forWorkspace()->orderBy('position')->get();
    }

    public function store(Request $request): ListStatus
    {
        $data = $request->validate([
            'name' => 'required|string|max:50',
            'color' => 'required|string|max:30',
            'icon' => 'required|string|max:50',
            'isDone' => 'boolean',
        ]);
        $data['is_done'] = $data['isDone'] ?? false;
        unset($data['isDone']);

        return app(ManageLists::class)->createStatus(workspace(), $data);
    }

    public function update(Request $request, string $id): ListStatus
    {
        $status = ListStatus::forWorkspace()->findOrFail($id);
        $data = $request->only(['name', 'color', 'icon']);
        foreach (['isDone' => 'is_done', 'isDefault' => 'is_default'] as $alias => $field) {
            if ($request->has($alias)) {
                $data[$field] = $request->boolean($alias);
            }
        }

        return app(ManageLists::class)->updateStatus(workspace(), $status, $data);
    }

    public function reorder(Request $request): \Illuminate\Http\JsonResponse
    {
        app(ManageLists::class)->reorderStatuses(workspace(), $request->input('orders', []), strict: false);

        return response()->json(['success' => true]);
    }

    public function destroy(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $status = ListStatus::forWorkspace()->findOrFail($id);

        try {
            app(ManageLists::class)->deleteStatus(workspace(), $status, $request->input('replacementSlug'));
        } catch (ValidationException $exception) {
            return response()->json(['error' => $exception->getMessage()], 422);
        }

        return response()->json(['success' => true]);
    }
}
