<?php

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Channel;
use App\Models\Task;
use App\Models\Workspace;
use App\Domain\Work\Application\WorkVisibility;
use Illuminate\Support\Facades\Broadcast;
use Illuminate\Support\Str;

/**
 * Workspace channel authorization. Humans belong to a workspace only through
 * workspace_members; `users.workspace_id` is the agent ownership column and
 * must never admit a human (it can hold a stale/primary workspace).
 */
$isWorkspaceParticipant = function ($user, string $workspaceId): bool {
    if (($user->type ?? null) === 'agent') {
        return $user->workspace_id === $workspaceId;
    }

    return Str::isUuid($workspaceId) && $user->workspaces()->where('workspaces.id', $workspaceId)->exists();
};

Broadcast::channel('App.Models.User.{id}', function ($user, $id) {
    return (string) $user->id === (string) $id;
});

// Keep chat HTTP reads and realtime visibility on the same workspace and
// channel decision. Moderators outside a private channel or DM cannot listen.
Broadcast::channel('chat.{channelId}', function ($user, string $channelId) use ($isWorkspaceParticipant): bool {
    $channel = Channel::with('workspace')->find($channelId);

    return $channel?->workspace !== null
        && $isWorkspaceParticipant($user, $channel->workspace_id)
        && app(AuthorizationService::class)->allows($user, 'channel.read', $channel, workspace: $channel->workspace);
});

// Workspace-scoped online presence channel
Broadcast::channel('workspace.{workspaceId}.online', function ($user, $workspaceId) use ($isWorkspaceParticipant) {
    if (! $isWorkspaceParticipant($user, (string) $workspaceId)) {
        return false;
    }

    return [
        'id' => $user->id,
        'name' => $user->name,
        'presence' => $user->presence ?? 'online',
    ];
});

// Workspace-scoped task updates
Broadcast::channel('workspace.{workspaceId}.tasks', function ($user, $workspaceId) use ($isWorkspaceParticipant) {
    return $isWorkspaceParticipant($user, (string) $workspaceId);
});

// Workspace-scoped agent status updates
Broadcast::channel('workspace.{workspaceId}.agents', function ($user, $workspaceId) use ($isWorkspaceParticipant) {
    return $isWorkspaceParticipant($user, (string) $workspaceId);
});

// Workspace-scoped approval notifications
Broadcast::channel('workspace.{workspaceId}.approvals', function ($user, $workspaceId) use ($isWorkspaceParticipant) {
    return $isWorkspaceParticipant($user, (string) $workspaceId);
});

// User notifications - only the owner
Broadcast::channel('notifications.{userId}', function ($user, $userId) {
    return $user->id === $userId;
});

// Workspace-scoped VFS object change signals (App\Events\VfsObjectChanged).
// The payload is a refresh trigger with ids only; panels refetch through the
// permission-checked API, so workspace membership is sufficient here.
Broadcast::channel('workspace.{workspaceId}.vfs', function ($user, $workspaceId) use ($isWorkspaceParticipant) {
    return $isWorkspaceParticipant($user, (string) $workspaceId);
});

// A task topic is itself an identifier. Apply Work visibility before signing it.
Broadcast::channel('task.{id}', function ($user, string $id) use ($isWorkspaceParticipant) {
    if (! Str::isUuid($id)) {
        return false;
    }

    $workspaceId = Task::query()->whereKey($id)->value('workspace_id');

    if (! is_string($workspaceId) || ! $isWorkspaceParticipant($user, $workspaceId)) {
        return false;
    }

    $workspace = Workspace::query()->find($workspaceId);

    return $workspace !== null && app(WorkVisibility::class)->task($user, $workspace, $id) !== null;
});
