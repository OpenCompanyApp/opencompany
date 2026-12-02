<?php

namespace App\Domain\Accounts\Application;

use App\Models\Notification;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;

/** Owns the inbox queries. Both the workspace and the recipient constrain every read and update. */
class WorkspaceNotifications
{
    /** @return Builder<Notification> */
    public function inbox(Workspace $workspace, User $recipient, bool $unreadOnly = false): Builder
    {
        return Notification::forWorkspace($workspace)
            ->where('user_id', $recipient->id)
            ->when($unreadOnly, fn (Builder $query) => $query->where('is_read', false));
    }

    /** Mark this recipient's unread rows in a single idempotent update. */
    public function markAllRead(Workspace $workspace, User $recipient): void
    {
        $this->inbox($workspace, $recipient, true)->update(['is_read' => true]);
    }
}
