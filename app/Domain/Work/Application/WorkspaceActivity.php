<?php

namespace App\Domain\Work\Application;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Vfs\OpenCompany\Approvals\VfsSecretRedactor;
use App\Models\User;
use Illuminate\Database\Query\Builder;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\DB;

/**
 * Projects historical work records into a workspace timeline. Each lifecycle
 * event is a separate SQL row so filters and cursors apply to the actual event
 * time, even when a newer row produces an older event.
 */
class WorkspaceActivity
{
    public function __construct(private AuthorizationScopes $authorization) {}

    /** @param array<string, mixed> $filters */
    public function query(User $actor, array $filters): Builder
    {
        $workspace = workspace();
        $tasks = DB::table('tasks')->where('workspace_id', $workspace->id);
        $approvals = DB::table('approval_requests')->where('workspace_id', $workspace->id);
        $channels = $this->authorization->readableChannels($actor, $workspace)->select('channels.id');
        $messages = DB::table('messages')->join('channels', 'channels.id', '=', 'messages.channel_id')
            ->whereIn('messages.channel_id', $channels);
        $agents = DB::table('users')->where('type', 'agent')->where('workspace_id', $workspace->id);

        $sources = [
            'task_started' => [(clone $tasks)->whereIn('status', ['active', 'completed']), 'tasks.id', 'agent_id', 'started_at', 'title', 'task'],
            'task_completed' => [(clone $tasks)->where('status', 'completed'), 'tasks.id', 'agent_id', 'completed_at', 'title', 'task'],
            'task_failed' => [(clone $tasks)->where('status', 'failed')->whereNotNull('started_at'), 'tasks.id', 'agent_id', 'updated_at', 'title', 'task'],
            'approval_needed' => [clone $approvals, 'approval_requests.id', 'requester_id', 'created_at', 'title', 'approval'],
            'approval_granted' => [(clone $approvals)->where('status', 'approved')->whereNotNull('responded_by_id'), 'approval_requests.id', 'responded_by_id', 'responded_at', 'title', 'approval'],
            'approval_rejected' => [(clone $approvals)->where('status', 'rejected')->whereNotNull('responded_by_id'), 'approval_requests.id', 'responded_by_id', 'responded_at', 'title', 'approval'],
            'message' => [$messages, 'messages.channel_id', 'messages.author_id', 'messages.timestamp', 'channels.name', 'channel'],
            'agent_spawned' => [$agents, 'users.id', 'users.id', 'created_at', 'name', 'agent'],
        ];

        $timeline = null;
        foreach ($sources as $type => [$query, $subject, $actorId, $time, $label, $kind]) {
            if (isset($filters['type']) && $type !== $filters['type']) {
                continue;
            }

            // The projections contain only identifiers, captions and the
            // optional approval amount. Private message text is never selected.
            $recordId = $type === 'message' ? 'messages.id' : $subject;
            $amount = $kind === 'approval' ? 'amount' : 'CAST(NULL AS DECIMAL)';
            $query->selectRaw(
                "? || ':' || CAST({$recordId} AS VARCHAR) AS id, CAST(? AS VARCHAR) AS type, CAST(? AS VARCHAR) AS subject_type,
                CAST({$subject} AS VARCHAR) AS subject_id, {$actorId} AS actor_id,
                {$time} AS occurred_at, {$label} AS label, {$amount} AS amount",
                [$type, $type, $kind],
            )->whereNotNull($time)
                ->when(isset($filters['actor_id']), fn ($q) => $q->where($actorId, $filters['actor_id']))
                ->when(isset($filters['since']), fn ($q) => $q->where($time, '>=', $filters['since']));

            $timeline = $timeline ? $timeline->unionAll($query) : $query;
        }

        return DB::query()->fromSub($timeline, 'activity');
    }

    /** @param Collection<int, object> $rows */
    public function addActors(Collection $rows): void
    {
        $actors = User::query()->whereIn('id', $rows->pluck('actor_id')->filter()->unique()->values())
            ->where(fn ($query) => $query
                ->where(fn ($agent) => $agent->where('type', 'agent')->where('workspace_id', workspace()->id))
                ->orWhereHas('workspaces', fn ($member) => $member->where('workspaces.id', workspace()->id)))
            ->get()->keyBy('id');

        foreach ($rows as $row) {
            $row->actor = $actors->get($row->actor_id);
            $row->label = $row->subject_type === 'approval'
                ? VfsSecretRedactor::redact($row->label)
                : $row->label;
            $prefix = match ($row->type) {
                'task_started' => 'Started working on: ',
                'task_completed' => 'Completed task: ',
                'task_failed' => 'Task failed: ',
                'approval_needed' => 'Approval request: ',
                'approval_granted' => 'Approved: ',
                'approval_rejected' => 'Rejected: ',
                'message' => 'Sent message in #',
                'agent_spawned' => 'Agent ',
            };
            $row->description = $prefix.$row->label.($row->type === 'agent_spawned' ? ' was created' : '');
        }
    }
}
