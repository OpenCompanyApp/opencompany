<?php

namespace App\Domain\Accounts\Application;

use App\Models\Notification;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Closure;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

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

    /**
     * Limit actor summaries to workspace participants. Historic rows can carry
     * an actor ID from an import or a person who has since left the workspace.
     *
     * @return Closure(BelongsTo<User, Notification>): void
     */
    public static function actorScope(string $workspaceId): Closure
    {
        return static function (BelongsTo $actor) use ($workspaceId): void {
            $actor->where(function (Builder $visible) use ($workspaceId): void {
                $visible->where(fn (Builder $agent) => $agent->where('type', 'agent')->where('workspace_id', $workspaceId))
                    ->orWhereIn('id', WorkspaceMember::where('workspace_id', $workspaceId)->select('user_id'));
            });
        };
    }

    /** Change read state only in the actor's workspace inbox. */
    public function updateReadState(Workspace $workspace, User $actor, string $id, bool $read): Notification
    {
        $item = $this->inbox($workspace, $actor)->findOrFail($id);
        $item->update(['is_read' => $read]);

        return $item->load(['actor' => self::actorScope($workspace->id)]);
    }

    /** Mark this recipient's unread rows in a single idempotent update. */
    public function markAllRead(Workspace $workspace, User $recipient): void
    {
        $this->inbox($workspace, $recipient, true)->update(['is_read' => true]);
    }
}
