<?php

namespace App\Domain\Chat\Application;

use App\Domain\Work\Application\ManageTasks;
use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\Task;
use App\Models\User;
use Illuminate\Support\Str;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;

/**
 * Chat's view of agent work. The channel must already be readable or writable
 * for each operation. Work owns the actual task transition and cancellation.
 */
class ConversationRuntime
{
    /** @return Builder<Task> */
    public function responseTasks(Channel $channel): Builder
    {
        return Task::query()
            ->where('workspace_id', $channel->workspace_id)
            ->where('channel_id', $channel->id)
            ->where('source', Task::SOURCE_CHAT)
            ->whereNull('parent_task_id');
    }

    /** @return Builder<ApprovalRequest> */
    public function approvalCards(Channel $channel): Builder
    {
        return ApprovalRequest::query()->where('workspace_id', $channel->workspace_id)
            ->where('channel_id', $channel->id)->where('status', 'pending');
    }

    /** Stop only a chat response in the selected channel. */
    public function cancel(User $actor, Channel $channel, string $task, ManageTasks $tasks): void
    {
        // Preserve the missing-resource response for malformed native UUID keys.
        abort_unless(Str::isUuid($task), 404);

        DB::transaction(function () use ($actor, $channel, $task, $tasks): void {
            $response = $this->responseTasks($channel)->lockForUpdate()->findOrFail($task);
            if (! $response->isTerminal()) {
                $tasks->transition($actor, $response->id, 'cancel');
            }
        });
    }
}
