<?php

namespace App\Domain\Work\Application;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Authorization\Application\OnBehalfOf;
use App\Models\AgentRunRecord;
use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Str;

/**
 * Caller-visible Work in a specific workspace. Standalone records inherit
 * workspace visibility. A channel-bound record inherits channel.read, even
 * for workspace administrators and for the agent who requested the work.
 */
class WorkVisibility
{
    public function __construct(
        private AuthorizationScopes $scopes,
        private AuthorizationService $authorization,
        private OnBehalfOf $onBehalfOf,
    ) {}

    /** @return Builder<Task> */
    public function tasks(User $actor, Workspace $workspace): Builder
    {
        return $this->constrain(Task::query(), $actor, $workspace);
    }

    /**
     * A run can point at protected work and store its own channel and trace.
     *
     * @return Builder<AgentRunRecord>
     */
    public function runs(User $actor, Workspace $workspace): Builder
    {
        return $this->constrain(AgentRunRecord::query(), $actor, $workspace)
            ->whereIn('task_id', $this->tasks($actor, $workspace)->select('tasks.id'));
    }

    /** @return Builder<ApprovalRequest> */
    public function approvals(User $actor, Workspace $workspace): Builder
    {
        return $this->constrain(ApprovalRequest::query(), $actor, $workspace);
    }

    /** @return Builder<Channel> */
    public function channels(User $actor, Workspace $workspace): Builder
    {
        $principalId = $actor->type === 'agent' ? $this->onBehalfOf->currentPrincipalId() : null;
        $principal = $principalId === null ? null : User::query()->find($principalId);
        $channels = $this->scopes->readableChannels($actor, $workspace, $principal);

        // A deleted principal cannot silently widen an agent's access.
        return $channels->when($principalId !== null && $principal === null, fn ($query) => $query->whereRaw('1 = 0'));
    }

    /**
     * Apply the same boundary to relationship builders before loading rows or
     * counting them. Qualify against the query model so self-relations can
     * use their framework-assigned table alias.
     *
     * @template TModel of Model
     *
     * @param  Builder<TModel>  $query
     * @return Builder<TModel>
     */
    public function constrain(Builder $query, User $actor, Workspace $workspace): Builder
    {
        $query->where($query->qualifyColumn('workspace_id'), $workspace->id);
        $member = $actor->type === 'agent'
            ? $actor->workspace_id === $workspace->id
            : $this->authorization->allows($actor, 'workspace.read', $workspace, workspace: $workspace);
        if (! $member) {
            return $query->whereRaw('1 = 0');
        }

        $channel = $query->qualifyColumn('channel_id');

        return $query->where(fn (Builder $visible) => $visible->whereNull($channel)
            ->orWhereIn($channel, $this->channels($actor, $workspace)->select('channels.id')));
    }

    /**
     * Historical tasks can link across channels. The parent key is projected
     * only when the caller can read the referenced record.
     *
     * @param  Builder<Task>  $query
     * @return Builder<Task>
     */
    public function withVisibleParent(User $actor, Builder $query, Workspace $workspace): Builder
    {
        return $query->withExists([
            'parentTask as parent_is_visible' => fn (Builder $parent) => $this->constrain($parent, $actor, $workspace),
        ]);
    }

    /** Resolve tool targets against the agent's own workspace, even outside HTTP. */
    public function taskForAgent(User $agent, string $id): ?Task
    {
        $workspace = $agent->workspace;

        return $workspace === null ? null : $this->task($agent, $workspace, $id);
    }

    /** Resolve a visible task ID without passing malformed values to a UUID column. */
    public function task(User $actor, Workspace $workspace, string $id): ?Task
    {
        return Str::isUuid($id) ? $this->tasks($actor, $workspace)->find($id) : null;
    }
}
