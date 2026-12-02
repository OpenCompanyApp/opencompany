<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Chat\Application\Channels;
use App\Events\ChatTypingChanged;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Chat\ChannelListRequest;
use App\Http\Requests\V1\Chat\CreateChannelRequest;
use App\Http\Requests\V1\Chat\ParticipantListRequest;
use App\Http\Requests\V1\Chat\TypingRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Chat\ChannelResource;
use App\Http\Resources\V1\Chat\MembershipResource;
use App\Http\Resources\V1\Chat\ParticipantResource;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Services\Chat\DirectMessageParticipantRejected;
use App\Services\Chat\DirectMessageResolver;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Validation\ValidationException;

/** REST transport for v1 chat discovery, DM opening and channel membership. */
class ChannelController
{
    private const RELATIONS = ['users', 'latestMessage.author'];

    public function __construct(private readonly Channels $channels) {}

    public function index(ChannelListRequest $request): CursorResourceCollection
    {
        $cursor = $request->byId();
        $page = $this->channels->readable($request->actor(), $request->validated('type'), $request->validated('provider'))
            ->with(self::RELATIONS)->orderBy('id')
            ->cursorPaginate($request->limit(), cursor: $cursor);

        return new CursorResourceCollection($page, ChannelResource::class);
    }

    public function participants(ParticipantListRequest $request): CursorResourceCollection
    {
        $type = $request->validated('type');
        $cursor = $request->byId();
        $page = $this->channels->participants()->when($type !== null, fn ($query) => $query->where('type', $type))
            ->orderBy('id')
            ->cursorPaginate($request->limit(), cursor: $cursor);

        return new CursorResourceCollection($page, ParticipantResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $channel): ChannelResource
    {
        return new ChannelResource($this->channels->resolve($request->actor(), $channel)->load(self::RELATIONS));
    }

    public function store(CreateChannelRequest $request): JsonResponse
    {
        $this->channels->authorizeCreation($request->actor(), $request->validated('member_ids', []));

        return app(IdempotentReplay::class)->run($request, function () use ($request): JsonResponse {
            $channel = $this->channels->create(
                $request->actor(), $request->validated('name'), $request->validated('type', 'public'),
                $request->validated('description'), $request->validated('member_ids', []),
            );

            return (new ChannelResource($channel->load(self::RELATIONS)))->response()->setStatusCode(201);
        });
    }

    /** Return the canonical channel for a pair. Repeating the request opens the same DM. */
    public function openDirect(EmptyRequest $request, string $workspace, string $participant, DirectMessageResolver $resolver): ChannelResource
    {
        try {
            $dm = $resolver->openForActor($request->actor(), $participant);
        } catch (DirectMessageParticipantRejected $rejected) {
            if ($rejected->reason === DirectMessageParticipantRejected::REASON_SELF) {
                throw ValidationException::withMessages(['participant' => $rejected->getMessage()]);
            }

            abort(404);
        }

        return $this->show($request, $workspace, $dm->channel_id);
    }

    public function addMember(EmptyRequest $request, string $workspace, string $channel, string $participant): MembershipResource
    {
        $actor = $request->actor();
        $resolved = $this->channels->resolve($actor, $channel);

        return new MembershipResource($this->channels->addMember($actor, $resolved, $participant));
    }

    public function removeMember(EmptyRequest $request, string $workspace, string $channel, string $participant): Response
    {
        $actor = $request->actor();
        $resolved = $this->channels->resolve($actor, $channel);
        $this->channels->participants()->findOrFail($participant);
        $this->channels->removeMember($actor, $resolved, $participant);

        return response()->noContent();
    }

    public function markRead(EmptyRequest $request, string $workspace, string $channel): Response
    {
        $actor = $request->actor();
        $this->channels->markRead($actor, $this->channels->resolve($actor, $channel));

        return response()->noContent();
    }

    public function typing(TypingRequest $request, string $workspace, string $channel): Response
    {
        $actor = $request->actor();
        // Typing identifies the caller to the channel's readers without posting a message.
        $resolved = $this->channels->resolve($actor, $channel);
        safeBroadcast(new ChatTypingChanged($resolved->id, $actor->id, $request->validated('is_typing')), 'channel typing');

        return response()->noContent();
    }
}
