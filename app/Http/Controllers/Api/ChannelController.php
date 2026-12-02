<?php

namespace App\Http\Controllers\Api;

use App\Domain\Chat\Application\Channels;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Controllers\Controller;
use App\Models\Channel;
use App\Models\ChannelMember;
use App\Models\Message;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\ValidationException;

/**
 * Channel API: listing, reading, creating and membership.
 *
 * Authorization (GIN-1198, GIN-1146): every read and write asks
 * AuthorizationService (`channel.read`, `channel.create`, `channel.join`,
 * `channel.leave`, `channel.manage_members`) before any query result or
 * side effect leaves this controller. Lists use
 * AuthorizationScopes::readableChannels(), the query form of the same rule.
 * Public channels are open to workspace members; private channels and DMs
 * need membership; external bridges need membership or workspace admin.
 * Unreadable channels are a 404, like missing ones.
 */
class ChannelController extends Controller
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly Channels $channels,
    ) {}

    /**
     * @return \Illuminate\Support\Collection<int, mixed>
     */
    public function index(Request $request)
    {
        $channels = $this->channels->readable($request->user(), $request->query('type'), $request->query('provider'))
            ->with(['users', 'creator', 'latestMessage.author'])
            ->orderByDesc('updated_at')
            ->get();

        return $channels->map(function ($channel) {
            $channelArray = $channel->toArray();
            $channelArray['members'] = $channel->users->toArray();
            unset($channelArray['users']);

            // Include latest message preview for sidebar
            /** @var Message|null $latestMessage */
            $latestMessage = $channel->latestMessage;
            if ($latestMessage) {
                $channelArray['latest_message'] = [
                    'id' => $latestMessage->id,
                    'content' => $latestMessage->content,
                    'author' => $latestMessage->author ? [
                        'id' => $latestMessage->author->id,
                        'name' => $latestMessage->author->name,
                        'type' => $latestMessage->author->type,
                    ] : null,
                    'timestamp' => $latestMessage->timestamp ?? $latestMessage->created_at,
                ];
            }

            return $channelArray;
        });
    }

    /**
     * @return array<string, mixed>
     */
    public function show(Request $request, string $id)
    {
        $channel = Channel::forWorkspace()->with(['users', 'creator'])->findOrFail($id);
        $this->authorization->authorize($request->user(), 'channel.read', $channel);

        $channelArray = $channel->toArray();
        $channelArray['members'] = $channel->users->toArray();
        unset($channelArray['users']);
        return $channelArray;
    }

    /**
     * Create a public or private channel. The authenticated user is always
     * the creator and channel admin (a client-supplied creatorId is ignored);
     * every other member must be a member or agent of this workspace. DMs are
     * created through the DM endpoints, external channels by bridges.
     *
     * @return array<string, mixed>|JsonResponse
     */
    public function store(Request $request)
    {
        $actor = $request->user();
        $this->authorization->authorize($actor, 'channel.create', workspace());

        $validated = $request->validate([
            'name' => 'required|string|max:255',
            'type' => 'sometimes|string|in:public,private',
            'description' => 'nullable|string',
            'memberIds' => 'sometimes|array',
            'memberIds.*' => 'string',
        ]);

        try {
            $channel = $this->channels->create(
                $actor, $validated['name'], $validated['type'] ?? 'public',
                $validated['description'] ?? null, $validated['memberIds'] ?? [],
                concealForeign: false,
            );
        } catch (ValidationException) {
            return response()->json(['message' => 'Every member must belong to this workspace.', 'error' => 'target_not_in_workspace'], 422);
        }

        $channel->load(['users', 'creator']);
        $channelArray = $channel->toArray();
        $channelArray['members'] = $channel->users->toArray();
        unset($channelArray['users']);

        return $channelArray;
    }

    /**
     * Add a member. Adding yourself to a public channel is `channel.join`;
     * adding anyone else needs `channel.manage_members` (channel admin or
     * workspace moderator) and a target inside this workspace.
     */
    public function addMember(Request $request, string $channelId): ChannelMember
    {
        $channel = Channel::forWorkspace()->findOrFail($channelId);
        return $this->channels->addMember($request->user(), $channel, (string) $request->input('userId', ''), concealForeign: false)->load('user');
    }

    /** Leaving is channel.leave, while removing another user is channel.manage_members. */
    public function removeMember(Request $request, string $channelId, string $userId): JsonResponse
    {
        $channel = Channel::forWorkspace()->findOrFail($channelId);
        $this->channels->removeMember($request->user(), $channel, $userId);

        return response()->json(['success' => true]);
    }

    public function markRead(Request $request, string $channelId): JsonResponse
    {
        $channel = Channel::forWorkspace()->findOrFail($channelId);
        $this->authorization->authorize($request->user(), 'channel.read', $channel);

        $this->channels->markRead($request->user(), $channel);

        return response()->json(['success' => true]);
    }

    public function typing(Request $request, string $channelId): JsonResponse
    {
        $channel = Channel::forWorkspace()->findOrFail($channelId);
        $this->authorization->authorize($request->user(), 'channel.read', $channel);

        return response()->json([
            'channelId' => $channelId,
            'userId' => auth()->id(),
            'userName' => auth()->user()->name,
            'isTyping' => $request->input('isTyping'),
        ]);
    }

    /**
     * @return \Illuminate\Database\Eloquent\Collection<int, Message>
     */
    public function pinned(Request $request, string $channelId)
    {
        $channel = Channel::forWorkspace()->findOrFail($channelId);
        $this->authorization->authorize($request->user(), 'channel.read', $channel);

        return Message::where('channel_id', $channelId)
            ->where('is_pinned', true)
            ->with(['author', 'reactions.user', 'attachments'])
            ->orderBy('pinned_at', 'desc')
            ->get();
    }
}
