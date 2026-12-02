<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Chat\Application\Channels;
use App\Domain\Chat\Application\Messages;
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
        $cursor = $request->cursor([
            'id' => fn ($id) => is_string($id) && $id !== '' && strlen($id) <= 255 && ! str_contains($id, "\0"),
            'created_at' => self::validTime(...),
        ]);

        $query = $resolved->messages()->with(Messages::RELATIONS);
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
            $query->where(fn ($boundary) => $boundary
                ->where('created_at', $operator, $anchor->created_at)
                ->orWhere(fn ($tie) => $tie->where('created_at', $anchor->created_at)->where('id', $operator, $anchor->id)));
        }

        $page = $query->orderByDesc('created_at')->orderByDesc('id')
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
        $message = $this->messages->post(
            $actor, $resolved, $request->validated('content'), $request->validated('reply_to_id'),
            $request->validated('attachment_ids', []),
        );

        return (new MessageResource($message->load(Messages::RELATIONS)))->response()->setStatusCode(201);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $channel, string $message): Response
    {
        $this->messages->delete($request->actor(), $this->resolve($request, $channel, $message));

        return response()->noContent();
    }

    public function addReaction(CreateReactionRequest $request, string $workspace, string $channel, string $message): JsonResponse
    {
        $reaction = $this->messages->addReaction($request->actor(), $this->resolve($request, $channel, $message), $request->validated('emoji'));

        return (new ReactionResource($reaction))->response()->setStatusCode(201);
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

    public function compact(EmptyRequest $request, string $workspace, string $channel): CompactionResource
    {
        $results = $this->messages->compact($this->channels->resolve($request->actor(), $channel, 'channel.post'));
        if ($results === null) {
            throw ValidationException::withMessages(['channel' => 'No agents in this channel.']);
        }

        return new CompactionResource($results);
    }

    /** Readability is checked before looking up any child identifier. */
    private function resolve(V1Request $request, string $channel, string $message): Message
    {
        $resolved = $this->channels->resolve($request->actor(), $channel);
        $record = $resolved->messages()->findOrFail($message);
        $record->setRelation('channel', $resolved);

        return $record;
    }

    /** Laravel encodes the database ordering timestamp in its storage format. */
    private static function validTime(mixed $value): bool
    {
        if (! is_string($value) || ! preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value)) {
            return false;
        }

        $time = \DateTimeImmutable::createFromFormat('!Y-m-d H:i:s', $value);

        return $time !== false && $time->format('Y-m-d H:i:s') === $value && ! str_starts_with($value, '0000-');
    }
}
