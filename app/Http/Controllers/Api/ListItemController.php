<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Controllers\Controller;
use App\Models\ListItem;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

class ListItemController extends Controller
{
    /** @return Collection<int, ListItem> */
    public function index(): Collection
    {
        return ListItem::forWorkspace()->with(['assignee', 'creator', 'collaborators', 'channel'])
            ->orderBy('position')
            ->get();
    }

    public function show(string $id): ListItem
    {
        return ListItem::forWorkspace()->with(['assignee', 'creator', 'collaborators', 'channel', 'comments.author'])
            ->findOrFail($id);
    }

    public function store(Request $request): ListItem|JsonResponse
    {
        $fields = $this->itemFields($request, ['title', 'description', 'status', 'priority'], ['isFolder']);
        if (! ($fields['is_folder'] ?? false) && empty($fields['parent_id'])) {
            return response()->json(['error' => 'Items must belong to a project (parentId is required).'], 422);
        }

        $item = app(ManageLists::class)->createItem(workspace(), $fields, $request->input('creatorId'), $request->user());

        return $item->load(['assignee', 'creator', 'collaborators', 'channel']);
    }

    public function update(Request $request, string $id): ListItem
    {
        $item = ListItem::forWorkspace()->findOrFail($id);
        $fields = $this->itemFields($request, ['title', 'description', 'status', 'priority', 'position']);
        $item = app(ManageLists::class)->updateItem(workspace(), $item, $fields, $request->user());

        return $item->load(['assignee', 'creator', 'collaborators', 'channel']);
    }

    public function destroy(string $id): JsonResponse
    {
        $item = ListItem::forWorkspace()->findOrFail($id);
        app(ManageLists::class)->trashItem(workspace(), $item, auth()->id() !== null ? (string) auth()->id() : null);

        return response()->json(['success' => true]);
    }

    public function reorder(Request $request): JsonResponse
    {
        $orders = $request->input('itemOrders') ?? $request->input('taskOrders') ?? [];
        app(ManageLists::class)->reorderItems(workspace(), $orders, strict: false);

        return response()->json(['success' => true]);
    }

    /**
     * Translate legacy input aliases at the HTTP edge before using the shared service.
     *
     * @param  list<string>  $fields
     * @param  list<string>  $aliases
     * @return array<string, mixed>
     */
    private function itemFields(Request $request, array $fields, array $aliases = []): array
    {
        $data = $request->only($fields);
        foreach (['parentId', 'assigneeId', 'channelId', 'dueDate', 'collaboratorIds', ...$aliases] as $alias) {
            if ($request->has($alias)) {
                $data[Str::snake($alias)] = $request->input($alias);
            }
        }

        return $data;
    }
}
