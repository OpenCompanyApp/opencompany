<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Chat\Application\Channels;
use App\Domain\Chat\Application\Messages;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Chat\CreateMessageRequest;
use App\Http\Requests\V1\Chat\CreateReactionRequest;
use App\Http\Requests\V1\Chat\MessageListRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\Chat\CompactionResource;
use App\Http\Resources\V1\Chat\MessageResource;
use App\Http\Resources\V1\Chat\ReactionResource;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Models\Message;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Validation\ValidationException;

/** REST transport for a single authorized channel's message history and mutations. */
class MessageController
{
    public function __construct(private readonly Channels $channels, private readonly Messages $messages) {}

    /** Read a page with the same stable order for history, threads and pins. */
    public function index(MessageListRequest $request, string $workspace, string $channel): CursorResourceCollection
    {
        $resolved = $this->channels->resolve($request->actor(), $channel);
        $cursor = $request->byCreatedAt();

        // Historic imports can omit created_at. Use the same fallback in
        // display, the anchor filter and both directions of keyset paging.
        $messageTime = 'coalesce(created_at, "timestamp")';
        $query = $resolved->messages()->with(Messages::RELATIONS)
            ->select('messages.*')->selectRaw($messageTime.' as message_at');
        if ($reply = $request->validated('reply_to_id')) {
            $resolved->messages()->findOrFail($reply);
            $query->where('reply_to_id', $reply);
        }
        if (($pinned = $request->validated('pinned')) !== null) {
            $query->where('is_pinned', $pinned === 'true');
        }
        $before = $request->validated('before');
        $anchorId = $before ?? $request->validated('after');
        if ($anchorId !== null) {
            $anchor = $resolved->messages()->findOrFail($anchorId);
            $operator = $before !== null ? '<' : '>';
            $anchorTime = $anchor->created_at ?? $anchor->timestamp;
            $query->where(fn ($boundary) => $boundary
                ->whereRaw($messageTime.' '.$operator.' ?', [$anchorTime])
                ->orWhere(fn ($tie) => $tie->whereRaw($messageTime.' = ?', [$anchorTime])->where('id', $operator, $anchor->id)));
        }

        $page = $query->orderByDesc('message_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $cursor);

        return new CursorResourceCollection($page, MessageResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $channel, string $message): MessageResource
    {
        return new MessageResource($this->resolve($request, $channel, $message)->load(Messages::RELATIONS));
    }

    public function store(CreateMessageRequest $request, string $workspace, string $channel): JsonResponse
    {
        $actor = $request->actor();
        $resolved = $this->channels->resolve($actor, $channel);
        $this->messages->assertPostReferences($actor, $resolved, $request->validated('reply_to_id'), $request->validated('attachment_ids', []));

        return app(IdempotentReplay::class)->run($request, function () use ($actor, $resolved, $request): JsonResponse {
            $message = $this->messages->post(
                $actor, $resolved, $request->validated('content'), $request->validated('reply_to_id'),
                $request->validated('attachment_ids', []), forceAsync: true,
            );

            return (new MessageResource($message->load(Messages::RELATIONS)))->response()->setStatusCode(201);
        });
    }

    public function destroy(EmptyRequest $request, string $workspace, string $channel, string $message): Response
    {
        $this->messages->delete($request->actor(), $this->resolve($request, $channel, $message));

        return response()->noContent();
    }

    public function addReaction(CreateReactionRequest $request, string $workspace, string $channel, string $message): JsonResponse
    {
        $actor = $request->actor();
        $record = $this->resolve($request, $channel, $message, 'channel.post');
        $ensure = function () use ($request, $actor, $record): JsonResponse {
            $reaction = $this->messages->addReaction($actor, $record, $request->validated('emoji'));

            return (new ReactionResource($reaction))->response()->setStatusCode($reaction->wasRecentlyCreated ? 201 : 200);
        };

        return $request->hasHeader('Idempotency-Key')
            ? app(IdempotentReplay::class)->run($request, $ensure)
            : $ensure();
    }

    public function removeReaction(EmptyRequest $request, string $workspace, string $channel, string $message, string $reaction): Response
    {
        $this->messages->removeReaction($request->actor(), $this->resolve($request, $channel, $message), $reaction);

        return response()->noContent();
    }

    public function pin(EmptyRequest $request, string $workspace, string $channel, string $message): MessageResource
    {
        $pinned = $this->messages->setPin($request->actor(), $this->resolve($request, $channel, $message), true);

        return new MessageResource($pinned->load(Messages::RELATIONS));
    }

    public function unpin(EmptyRequest $request, string $workspace, string $channel, string $message): Response
    {
        $this->messages->setPin($request->actor(), $this->resolve($request, $channel, $message), false);

        return response()->noContent();
    }

    public function compact(EmptyRequest $request, string $workspace, string $channel): JsonResponse
    {
        $resolved = $this->channels->resolve($request->actor(), $channel, 'channel.post');

        return app(IdempotentReplay::class)->run($request, function () use ($resolved): JsonResponse {
            $results = $this->messages->compact($resolved);
            if ($results === null) {
                throw ValidationException::withMessages(['channel' => 'No agents in this channel.']);
            }

            return (new CompactionResource($results))->response();
        });
    }

    /** Readability is checked before looking up any child identifier. */
    private function resolve(V1Request $request, string $channel, string $message, string $action = 'channel.read'): Message
    {
        $resolved = $this->channels->resolve($request->actor(), $channel, $action);
        $record = $resolved->messages()->findOrFail($message);
        $record->setRelation('channel', $resolved);

        return $record;
    }
}
