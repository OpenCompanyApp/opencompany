<?php

namespace App\Http\Controllers\Api;

use App\Domain\Accounts\Application\WorkspaceNotifications;
use App\Events\NotificationCreated;
use App\Http\Controllers\Controller;
use App\Models\Notification;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

/** Keeps the legacy response shape while sharing v1 inbox scoping. */
class NotificationController extends Controller
{
    public function __construct(private readonly WorkspaceNotifications $notifications) {}

    /**
     * @return \Illuminate\Database\Eloquent\Collection<int, Notification>
     */
    public function index(Request $request): \Illuminate\Database\Eloquent\Collection
    {
        return $this->notifications->inbox(workspace(), $request->user(), (bool) $request->input('unreadOnly'))
            ->with(['user', 'actor'])->latest()->get();
    }

    public function store(Request $request): Notification
    {
        $notification = Notification::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => workspace()->id,
            'type' => $request->input('type'),
            'title' => $request->input('title'),
            'message' => $request->input('message'),
            'user_id' => $request->input('userId'),
            'actor_id' => $request->input('actorId'),
            'action_url' => $request->input('actionUrl'),
            'metadata' => $request->input('metadata'),
            'is_read' => false,
        ]);

        // Legacy imports can reference any user ID. Only an inbox visible in
        // this workspace can publish a notification to that user's channel.
        if (workspace()->members()->where('users.id', $notification->user_id)->exists()) {
            safeBroadcast(new NotificationCreated($notification), 'notification created');
        }

        return $notification->load(['user', 'actor']);
    }

    public function update(Request $request, string $id): Notification
    {
        $notification = $this->notifications->inbox(workspace(), $request->user())
            ->findOrFail($id);

        $notification->update($request->only(['is_read']));

        return $notification->load(['user', 'actor']);
    }

    public function markAllRead(Request $request): \Illuminate\Http\JsonResponse
    {
        $this->notifications->markAllRead(workspace(), $request->user());

        return response()->json(['success' => true]);
    }

    public function count(Request $request): \Illuminate\Http\JsonResponse
    {
        $count = $this->notifications->inbox(workspace(), $request->user(), true)
            ->count();

        return response()->json(['count' => $count]);
    }
}
