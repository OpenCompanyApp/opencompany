<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Controllers\Controller;
use App\Models\ListItem;
use App\Models\ListItemComment;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/**
 * API for comments on kanban/list items.
 *
 * Comments inherit workspace scope from their parent ListItem, so each action
 * validates the item through forWorkspace() before reading or mutating comments.
 */
class ListItemCommentController extends Controller
{
    public function index(string $listItemId): mixed
    {
        ListItem::forWorkspace()->findOrFail($listItemId);

        // Return only top-level comments; replies are eager-loaded underneath so
        // the client can render threads without a second request.
        return ListItemComment::with(['author', 'replies.author'])
            ->where('list_item_id', $listItemId)
            ->whereNull('parent_id')
            ->orderBy('created_at', 'asc')
            ->get();
    }

    public function store(Request $request, string $listItemId): mixed
    {
        $item = ListItem::forWorkspace()->findOrFail($listItemId);
        $comment = app(ManageLists::class)->comment(
            $item, (string) auth()->id(), $request->input('content'), $request->input('parentId'),
        );

        return $comment->load('author');
    }

    public function destroy(string $listItemId, string $commentId): JsonResponse
    {
        ListItem::forWorkspace()->findOrFail($listItemId);

        // Delete is scoped by both comment ID and parent item so a stale comment
        // ID cannot remove a comment from another item.
        ListItemComment::where('id', $commentId)
            ->where('list_item_id', $listItemId)
            ->delete();

        return response()->json(['success' => true]);
    }
}
