<?php

namespace App\Http\Controllers\Api\V1\Account;

use App\Domain\Accounts\Application\WorkspaceNotifications;
use App\Http\Requests\V1\Account\NotificationListRequest;
use App\Http\Requests\V1\Account\UpdateNotificationRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Account\NotificationResource;
use App\Http\Resources\V1\Account\UnreadCountResource;
use App\Http\Resources\V1\CursorResourceCollection;
use Illuminate\Http\Response;

/** Serves the actor's inbox under the v1 workspace membership and write guards. */
class NotificationController
{
    public function __construct(private readonly WorkspaceNotifications $notifications) {}

    public function index(NotificationListRequest $request): CursorResourceCollection
    {
        $page = $this->notifications->inbox(workspace(), $request->actor(), $request->validated('unread_only') === 'true')
            ->with(['actor' => WorkspaceNotifications::actorScope(workspace()->id)])
            // Old imports can omit timestamps. Cursor columns must be non-null.
            ->select('notifications.*')
            ->selectRaw("coalesce(created_at, '1970-01-01 00:00:00') as inbox_at")
            ->orderByDesc('inbox_at')
            ->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $request->inboxCursor() ?? '');

        return new CursorResourceCollection($page, NotificationResource::class);
    }

    public function count(EmptyRequest $request): UnreadCountResource
    {
        return new UnreadCountResource($this->notifications->inbox(workspace(), $request->actor(), true)->count());
    }

    public function update(UpdateNotificationRequest $request, string $workspace, string $notification): NotificationResource
    {
        $item = $this->notifications->inbox(workspace(), $request->actor())->findOrFail($notification);
        $item->update($request->safe()->only(['is_read']));

        return new NotificationResource($item->load(['actor' => WorkspaceNotifications::actorScope(workspace()->id)]));
    }

    public function markAllRead(EmptyRequest $request): Response
    {
        $this->notifications->markAllRead(workspace(), $request->actor());

        return response()->noContent();
    }
}
