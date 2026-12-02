<?php

namespace App\Domain\Chat\Application;

use App\Domain\Authorization\Application\AuthorizationFacts;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Events\ChatMessageChanged;
use App\Events\MessageSent;
use App\Jobs\AgentRespondJob;
use App\Jobs\DispatchWithMutation;
use App\Models\Channel;
use App\Models\ChannelMember;
use App\Models\DirectMessage;
use App\Models\Message;
use App\Models\MessageAttachment;
use App\Models\MessageReaction;
use App\Models\Task;
use App\Models\User;
use App\Services\AgentChatService;
use App\Services\Chat\DirectMessageResolver;
use App\Services\Memory\ConversationCompactionService;
use App\Services\Memory\MemoryFlushService;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Str;

/**
 * Persists messages and message-adjacent state shared by v1 and legacy chat.
 * A caller resolves the channel in its workspace before passing it here.
 */
class Messages
{
    /** V1 resources use the same eager loads for reads, writes and realtime refreshes. */
    public const RELATIONS = ['author', 'reactions', 'attachments'];

    public function __construct(
        private readonly DirectMessageResolver $directMessages,
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationFacts $facts,
    ) {}

    /**
     * Recheck ownership and location of all inputs on a replay. An upload
     * attached by a committed request is still a valid reference. Only the
     * write path requires the upload to be unclaimed.
     *
     * @param  list<string>  $attachmentIds
     */
    public function assertPostReferences(User $actor, Channel $channel, ?string $replyId, array $attachmentIds): void
    {
        $this->authorization->authorize($actor, 'channel.post', $channel);
        if ($replyId !== null) {
            $channel->messages()->findOrFail($replyId);
        }
        if ($attachmentIds !== []) {
            abort_unless(MessageAttachment::query()->whereKey($attachmentIds)
                ->where('channel_id', $channel->id)->where('uploaded_by_id', $actor->id)->count() === count($attachmentIds), 404);
        }
    }

    /**
     * Publish one message and atomically claim staged uploads. Legacy callers
     * historically ignore invalid attachment IDs and return 422 for a missing
     * reply. V1 conceals any foreign or unclaimable ID with 404.
     *
     * @param  list<string>  $attachmentIds
     */
    public function post(User $actor, Channel $channel, ?string $content, ?string $replyId = null, array $attachmentIds = [], bool $legacy = false, bool $forceAsync = false): Message
    {
        $this->authorization->authorize($actor, 'channel.post', $channel);

        return DB::transaction(function () use ($actor, $channel, $content, $replyId, $attachmentIds, $legacy, $forceAsync): Message {
            if ($replyId !== null) {
                abort_unless($channel->messages()->whereKey($replyId)->exists(), $legacy ? 422 : 404, 'The reply target was not found in this channel.');
            }

            $message = $channel->messages()->create([
                'id' => Str::uuid()->toString(),
                'content' => $content ?? '',
                'author_id' => $actor->id,
                'reply_to_id' => $replyId,
                'timestamp' => now(),
            ]);

            // One conditional UPDATE guards concurrent claims. A partial
            // claim rolls back with the message if any requested ID is invalid.
            if ($attachmentIds !== []) {
                $claimed = MessageAttachment::query()->whereKey($attachmentIds)
                    ->where('channel_id', $channel->id)
                    ->where('uploaded_by_id', $actor->id)
                    ->whereNull('message_id')
                    ->update(['message_id' => $message->id]);
                abort_if(! $legacy && $claimed !== count($attachmentIds), 404);
            }

            $channel->forceFill(['last_message_at' => now()])->save();
            if ($channel->type === 'dm') {
                DirectMessage::query()->where('channel_id', $channel->id)->update(['last_message_at' => now()]);
            }

            $async = $forceAsync || config('app.agent_async', true);
            if ($async) {
                $this->handleAgentResponse($message, forceAsync: true);
            }
            $this->handleMentionedAgents($message);

            DB::afterCommit(function () use ($message, $async): void {
                try {
                    broadcast(new MessageSent($message))->toOthers();
                } catch (\Throwable $failure) {
                    Log::warning('Failed to publish chat message.', ['message_id' => $message->id, 'error' => $failure->getMessage()]);
                }
                if (! $async) {
                    $this->handleAgentResponse($message, forceAsync: false);
                }
            });

            return $message;
        });
    }

    /** Apply the message moderation rule, then notify channel subscribers. */
    public function delete(User $actor, Message $message): void
    {
        $this->authorization->authorize($actor, 'message.delete', $message);
        $message->delete();
        $this->invalidate($message, 'message.deleted');
    }

    /** Ensure one reaction per actor and emoji on the authorized message. */
    public function addReaction(User $actor, Message $message, string $emoji): MessageReaction
    {
        $this->authorization->authorize($actor, 'channel.post', $message->channel);
        // The relation and unique tuple let firstOrCreate recover the winner
        // of a concurrent insert, including inside a PostgreSQL savepoint.
        $reaction = $message->reactions()->firstOrCreate([
            'user_id' => $actor->id,
            'emoji' => $emoji,
        ], ['id' => Str::uuid()->toString()]);
        if ($reaction->wasRecentlyCreated) {
            // A keyed API request commits the reaction and receipt together.
            DB::afterCommit(fn () => $this->invalidate($message, 'message.updated'));
        }

        return $reaction;
    }

    public function removeReaction(User $actor, Message $message, string $reactionId): void
    {
        $reaction = $message->reactions()->findOrFail($reactionId);
        $this->authorization->authorize($actor, 'message.reaction.remove', $this->facts->reaction($reaction, $message->channel));
        $reaction->delete();
        $this->invalidate($message, 'message.updated');
    }

    public function setPin(User $actor, Message $message, bool $pinned): Message
    {
        $this->authorization->authorize($actor, 'channel.post', $message->channel);
        if ($message->is_pinned !== $pinned) {
            $message->update([
                'is_pinned' => $pinned,
                'pinned_at' => $pinned ? now() : null,
                'pinned_by_id' => $pinned ? $actor->id : null,
            ]);
            $this->invalidate($message, 'message.updated');
        }

        return $message;
    }

    private function invalidate(Message $message, string $name): void
    {
        safeBroadcast(new ChatMessageChanged($name, $message->channel_id, $message->id), $name);
    }

    private function handleAgentResponse(Message $message, bool $forceAsync): void
    {
        // Only DMs auto-trigger the other participant. Mentions in group-style
        // channels are handled separately below.
        $channel = Channel::forWorkspace()->find($message->channel_id);
        if (! $channel || $channel->type !== 'dm') {
            return;
        }

        // DirectMessage identifies the other participant. The resolver can
        // repair the browser-observed orphan DM case, but only when membership
        // is unambiguous and workspace-scoped.
        $dm = $this->directMessages->resolveAgentDmForMessage($channel, $message);
        if (! $dm) {
            return;
        }

        // Determine the other participant
        $otherUserId = $dm->user1_id === $message->author_id
            ? $dm->user2_id
            : $dm->user1_id;

        $otherUser = User::find($otherUserId);

        // Check if other user is an agent
        if (! $otherUser || $otherUser->type !== 'agent') {
            return;
        }

        // Production path: queue the agent job and create a pending task so UI,
        // retries, and runtime events all have a stable task record.
        if ($forceAsync || config('app.agent_async', true)) {
            $task = Task::createPending($message, $otherUser, $message->channel_id);
            DispatchWithMutation::configure(AgentRespondJob::dispatch($message, $otherUser, $message->channel_id, $task->id));

            return;
        }

        // Synchronous fallback exists only for local/dev setups that disable
        // async agents. It bypasses the newer AgentRun task pipeline.
        $responseText = app(AgentChatService::class)
            ->respond($otherUser, $message->channel_id, $message->content);

        $agentMessage = Message::create([
            'id' => Str::uuid()->toString(),
            'content' => $responseText,
            'channel_id' => $message->channel_id,
            'author_id' => $otherUser->id,
            'timestamp' => now(),
        ]);

        Channel::where('id', $message->channel_id)
            ->update(['last_message_at' => now()]);

        $dm->update(['last_message_at' => now()]);

        broadcast(new MessageSent($agentMessage));
    }

    private function handleMentionedAgents(Message $message): void
    {
        $channel = Channel::find($message->channel_id);
        if (! $channel || $channel->type === 'dm') {
            return; // DMs are handled by handleAgentResponse
        }

        // Mentions are name-based and workspace-scoped. Agents never respond to
        // their own message to avoid immediate self-trigger loops.
        $agents = User::where('type', 'agent')
            ->where('workspace_id', $channel->workspace_id)
            ->get();

        foreach ($agents as $agent) {
            if ($agent->id === $message->author_id) {
                continue; // Don't respond to own messages
            }

            // Match @AgentName case-insensitively. This is intentionally simple
            // until the UI provides durable mention IDs.
            if (preg_match('/@'.preg_quote($agent->name, '/').'\b/i', $message->content ?? '')
                && $this->authorization->allows($agent, 'channel.read', $channel)) {
                $task = Task::createPending($message, $agent, $message->channel_id);
                DispatchWithMutation::configure(AgentRespondJob::dispatch($message, $agent, $message->channel_id, $task->id));
            }
        }
    }

    /**
     * Run manual compaction after channel.post has been checked by the caller.
     *
     * @return list<array<string, int|string>>|null Null means no participating agent.
     */
    public function compact(Channel $channel): ?array
    {
        $agents = $this->resolveChannelAgents($channel);

        if ($agents->isEmpty()) {
            return null;
        }

        $compactor = app(ConversationCompactionService::class);
        $flusher = app(MemoryFlushService::class);
        $results = [];

        foreach ($agents as $agent) {
            // Manual compaction first gives each agent one flush opportunity so
            // durable facts can be saved before older transcript is summarized.
            try {
                $flusher->flush($channel->id, $agent);
            } catch (\Throwable $e) {
                Log::warning('Memory flush before compact failed', [
                    'error' => $e->getMessage(),
                    'agent' => $agent->name,
                ]);
            }

            $summary = $compactor->compact($channel->id, $agent);
            if ($summary) {
                $results[] = [
                    'agent' => $agent->name,
                    'messages_summarized' => $summary->messages_summarized,
                    'tokens_before' => $summary->tokens_before,
                    'tokens_after' => $summary->tokens_after,
                    'compaction_count' => $summary->compaction_count,
                    'summary_preview' => Str::limit($summary->summary, 200),
                ];
            }
        }

        return $results;
    }

    /**
     * Resolve agent users that participate in a channel.
     *
     * @return Collection<int, User>
     */
    private function resolveChannelAgents(Channel $channel): Collection
    {
        if ($channel->type === 'dm') {
            $dm = DirectMessage::where('channel_id', $channel->id)->first();
            if (! $dm) {
                return collect();
            }

            return User::where('type', 'agent')
                ->whereIn('id', [$dm->user1_id, $dm->user2_id])
                ->get();
        }

        // For external, public, and agent channels, compact each agent that is a
        // channel member. This keeps summaries agent-specific.
        $agentIds = ChannelMember::where('channel_id', $channel->id)
            ->pluck('user_id');

        return User::where('type', 'agent')
            ->whereIn('id', $agentIds)
            ->get();
    }
}
