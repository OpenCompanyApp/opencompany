<?php

namespace App\Domain\Agents\Application;

use App\Domain\Knowledge\Application\DeleteAgentIdentityTree;
use App\Models\DirectMessage;
use App\Models\Document;
use App\Models\User;
use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\DB;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * Deletes an agent and its protected system document tree.
 */
class DeleteAgent
{
    public function __construct(private DeleteAgentIdentityTree $identityTree) {}

    public function handle(User $agent, User $actor): void
    {
        try {
            DB::transaction(function () use ($agent, $actor): void {
                // Remove the participant lookup created during provisioning. The
                // conversation and any authored history retain their own lifecycle.
                DirectMessage::query()->where('workspace_id', $agent->workspace_id)
                    ->where(fn ($query) => $query->where('user1_id', $agent->id)->orWhere('user2_id', $agent->id))
                    ->delete();
                $this->identityTree->handle($agent);
                // Older provisioning used the first agent as the author of the
                // shared system folder. Reassign that folder alone so the
                // other identity trees can outlive their first teammate.
                Document::query()->where('workspace_id', $agent->workspace_id)
                    ->whereNull('parent_id')->where('title', 'agents')
                    ->where('is_folder', true)->where('is_system', true)
                    ->where('author_id', $agent->id)->update(['author_id' => $actor->id]);
                $agent->delete();
            });
        } catch (QueryException $exception) {
            $state = $exception->errorInfo[0] ?? null;
            if ($state === '23503' || ($state === '23000' && str_contains($exception->getMessage(), 'FOREIGN KEY constraint failed'))) {
                throw new ConflictHttpException('This agent is referenced by workspace history and cannot be removed.', $exception);
            }

            throw $exception;
        }
    }
}
