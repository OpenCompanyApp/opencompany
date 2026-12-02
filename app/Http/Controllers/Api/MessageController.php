<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Chat\Application\Attachments;
use App\Domain\Chat\Application\Channels;
use App\Domain\Chat\Application\Messages;
use App\Http\Controllers\Controller;
use App\Models\Message;
use App\Models\MessageReaction;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Collection;

/** Legacy chat response shapes, backed by the same message mutations as v1. */
class MessageController extends Controller
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationScopes $scopes,
        private readonly Channels $channels,
        private readonly Messages $messages,
        private readonly Attachments $attachments,
    ) {}

    /**
     * @return Collection<int, Message>
     */
    public function index(Request $request)
    {
        $query = Message::with(['author', 'reactions.user', 'attachments', 'replyTo.author', 'approvalRequest.requester', 'approvalRequest.respondedBy']);

        if ($request->has('channelId')) {
            // Workspace scope first (missing and foreign channels are the
            // same 404), then the actor's read access.
            $channel = $this->channels->resolve($request->user(), $request->input('channelId'));
            $query->where('channel_id', $channel->id);
        } else {
            // Invariant: without a channel the query is still limited to
            // channels of this workspace the actor may read.
            $query->whereIn('channel_id', $this->scopes->readableChannels($request->user(), workspace())->select('channels.id'));
        }

        $limit = min(max((int) $request->input('limit', 50), 1), 200);

        return $query->orderBy('created_at', 'desc')
            ->limit($limit)
            ->get()
            ->reverse()
            ->values();
    }

    public function store(Request $request): Message
    {
        $channel = $this->channels->resolve($request->user(), $request->input('channelId'), 'channel.post');
        $message = $this->messages->post(
            $request->user(), $channel, $request->input('content'), $request->input('replyToId'),
            (array) $request->input('attachmentIds', []), legacy: true,
        );

        return $message->load(['author', 'reactions.user', 'attachments', 'replyTo.author', 'approvalRequest.requester', 'approvalRequest.respondedBy']);
    }

    public function compact(Request $request, string $channelId): JsonResponse
    {
        $channel = $this->channels->resolve($request->user(), $channelId, 'channel.post');
        $results = $this->messages->compact($channel);
        if ($results === null) {
            return response()->json(['message' => 'No agents in this channel.'], 422);
        }

        return response()->json($results === []
            ? ['message' => 'Nothing to compact (fewer than 5 messages).']
            : ['message' => 'Compaction complete.', 'results' => $results]);
    }

    public function destroy(Request $request, string $id): JsonResponse
    {
        $this->messages->delete($request->user(), $this->workspaceMessage($id));

        return response()->json(['success' => true]);
    }

    public function addReaction(Request $request, string $messageId): MessageReaction
    {
        return $this->messages->addReaction($request->user(), $this->workspaceMessage($messageId), $request->input('emoji'))->load('user');
    }

    public function removeReaction(Request $request, string $messageId, string $reactionId): JsonResponse
    {
        $this->messages->removeReaction($request->user(), $this->workspaceMessage($messageId), $reactionId);

        return response()->json(['success' => true]);
    }

    /**
     * @return array{parentMessage: Message, replies: \Illuminate\Database\Eloquent\Collection<int, Message>}
     */
    public function thread(Request $request, string $messageId)
    {
        $parentMessage = $this->workspaceMessage($messageId);
        $this->authorization->authorize($request->user(), 'channel.read', $parentMessage->channel);
        $parentMessage->load(['author', 'reactions.user', 'attachments']);

        $replies = Message::with(['author', 'reactions.user', 'attachments'])
            ->where('reply_to_id', $parentMessage->id)
            ->where('channel_id', $parentMessage->channel_id)
            ->orderBy('created_at', 'asc')
            ->get();

        return [
            'parentMessage' => $parentMessage,
            'replies' => $replies,
        ];
    }

    public function pin(Request $request, string $messageId): Message
    {
        return $this->messages->setPin($request->user(), $this->workspaceMessage($messageId), true)
            ->load(['author', 'reactions.user', 'attachments']);
    }

    private function workspaceMessage(string $id): Message
    {
        return Message::whereHas('channel', fn ($q) => $q->where('workspace_id', workspace()->id))
            ->with('channel')
            ->findOrFail($id);
    }

    /** @return array<string, mixed> */
    public function uploadAttachment(Request $request): array
    {
        $request->validate(['file' => 'required|file', 'channelId' => 'required|string']);
        $channel = $this->channels->resolve($request->user(), $request->input('channelId'), 'channel.post');

        $attachment = $this->attachments->stage($request->user(), $channel, $request->file('file'));

        return array_replace($attachment->toArray(), ['url' => route('api.v1.chat.attachments.download', [
            'workspace' => $channel->workspace_id,
            'channel' => $channel->id,
            'attachment' => $attachment->id,
        ], absolute: false)]);
    }
}
