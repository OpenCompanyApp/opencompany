<?php

namespace App\Http\Controllers\Api;

use App\Domain\Chat\Application\Messages;
use App\Http\Controllers\Controller;
use App\Models\ChannelMember;
use App\Models\DirectMessage;
use App\Models\Message;
use App\Models\User;
use App\Services\Chat\DirectMessageParticipantRejected;
use App\Services\Chat\DirectMessageResolver;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/**
 * One-to-one direct message API for the authenticated user.
 *
 * Invariant: the authenticated user is always one participant. Conversations
 * are opened only through DirectMessageResolver::openForActor(), which rejects
 * self-DMs and targets outside the active workspace before any channel or
 * metadata is created. Foreign/unknown targets are 404 (no existence oracle);
 * self-DMs are 422.
 */
class DmController extends Controller
{
    public function __construct(
        private readonly DirectMessageResolver $directMessages,
        private readonly Messages $messages,
    ) {}

    /**
     * Get or create a DM conversation with a user.
     */
    public function show(string $userId): JsonResponse
    {
        try {
            $dm = $this->directMessages->openForActor(auth()->user(), $userId);
        } catch (DirectMessageParticipantRejected $rejected) {
            return $this->rejectedResponse($rejected);
        }

        $otherUser = User::findOrFail($userId);

        // Get messages for this conversation
        $messages = Message::with('author')
            ->where('channel_id', $dm->channel_id)
            ->orderBy('created_at', 'asc')
            ->get()
            ->map(function (Message $msg) {
                /** @var User $author */
                $author = $msg->author;

                return [
                    'id' => $msg->id,
                    'content' => $msg->content,
                    'author' => [
                        'id' => $author->id,
                        'name' => $author->name,
                        'avatar' => $author->avatar,
                        'type' => $author->type,
                        'agentType' => $author->agent_type,
                        'status' => $author->status,
                    ],
                    'timestamp' => $msg->created_at->toISOString(),
                ];
            });

        return response()->json([
            'id' => $dm->id,
            'channelId' => $dm->channel_id,
            'otherUser' => [
                'id' => $otherUser->id,
                'name' => $otherUser->name,
                'avatar' => $otherUser->avatar,
                'type' => $otherUser->type,
                'agentType' => $otherUser->agent_type,
                'status' => $otherUser->status,
            ],
            'messages' => $messages,
            'createdAt' => $dm->created_at->toISOString(),
        ]);
    }

    /**
     * Send a message in a DM conversation.
     */
    public function store(Request $request, string $userId): JsonResponse
    {
        $currentUserId = auth()->id();
        $currentUser = auth()->user();

        try {
            $dm = $this->directMessages->openForActor($currentUser, $userId);
        } catch (DirectMessageParticipantRejected $rejected) {
            return $this->rejectedResponse($rejected);
        }

        $message = $this->messages->post($currentUser, $dm->channel, $request->input('content'), legacy: true, forceAsync: true);

        // Build response with user's message
        $response = [
            'userMessage' => [
                'id' => $message->id,
                'content' => $message->content,
                'author' => [
                    'id' => $currentUser->id,
                    'name' => $currentUser->name,
                    'avatar' => $currentUser->avatar,
                    'type' => $currentUser->type,
                    'agentType' => $currentUser->agent_type,
                    'status' => $currentUser->status,
                ],
                'timestamp' => $message->created_at->toISOString(),
            ],
            'agentMessage' => null,
        ];

        return response()->json($response);
    }

    private function rejectedResponse(DirectMessageParticipantRejected $rejected): JsonResponse
    {
        if ($rejected->reason === DirectMessageParticipantRejected::REASON_SELF) {
            return response()->json(['message' => $rejected->getMessage(), 'error' => $rejected->reason], 422);
        }

        return response()->json(['message' => 'User not found.', 'error' => $rejected->reason], 404);
    }

    /**
     * Mark a DM conversation as read.
     */
    public function markRead(string $userId): JsonResponse
    {
        $currentUserId = auth()->id();

        $dm = DirectMessage::whereHas('channel', fn ($q) => $q->where('workspace_id', workspace()->id))
            ->where(function ($outer) use ($currentUserId, $userId) {
                $outer->where(function ($q) use ($currentUserId, $userId) {
                    $q->where('user1_id', $currentUserId)->where('user2_id', $userId);
                })->orWhere(function ($q) use ($currentUserId, $userId) {
                    $q->where('user1_id', $userId)->where('user2_id', $currentUserId);
                });
            })->first();

        if ($dm) {
            ChannelMember::where('channel_id', $dm->channel_id)
                ->where('user_id', $currentUserId)
                ->update(['last_read_at' => now()]);
        }

        return response()->json(['success' => true]);
    }
}
