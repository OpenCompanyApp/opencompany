<?php

namespace App\Domain\Accounts\Application;

use App\Domain\Authorization\Application\AuthorizationFacts;
use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Work\Application\WorkVisibility;
use App\Models\Channel;
use App\Models\Document;
use App\Models\Message;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Pagination\Cursor;
use Illuminate\Pagination\CursorPaginator;
use Illuminate\Support\Collection;

/** Finds workspace matches and applies the same channel and document visibility as their primary APIs. */
class WorkspaceSearch
{
    public const TYPES = ['users', 'channels', 'messages', 'tasks', 'documents'];

    public function __construct(
        private readonly AuthorizationScopes $scopes,
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationFacts $facts,
        private readonly WorkVisibility $work,
    ) {}

    /**
     * Search one resource type with stable ID ordering and bounded batches of policy decisions.
     *
     * @return CursorPaginator<int, Channel>|CursorPaginator<int, Document>|CursorPaginator<int, Message>|CursorPaginator<int, Task>|CursorPaginator<int, User>
     */
    public function page(User $actor, Workspace $workspace, string $term, string $type, int $limit, ?string $cursor, ?string $userType = null): CursorPaginator
    {
        if ($type !== 'documents') {
            return $this->matches($actor, $workspace, $term, $type)
                ->when($type === 'users' && $userType !== null, fn (Builder $query) => $query->where('type', $userType))
                ->orderBy('id')->cursorPaginate($limit, cursor: $cursor ?? '');
        }

        $query = $this->matches($actor, $workspace, $term, $type);
        $query->orderBy('id');

        // A cursor advances through visible results. A batch of hidden rows
        // must never shorten the page or make the remaining results unreachable.
        /** @var Collection<int, Document> $visible */
        $visible = new Collection;
        $boundary = Cursor::fromEncoded($cursor);
        if ($boundary !== null) {
            $reverse = $boundary->pointsToPreviousItems();
            $query->reorder('id', $reverse ? 'desc' : 'asc')->where('id', $reverse ? '<' : '>', $boundary->parameter('id'));
        }

        do {
            $batch = $query->limit(100)->get();
            $visible = $visible->concat($this->readableDocuments($actor, $workspace, $batch));
            if ($batch->count() < 100 || $visible->count() > $limit) {
                break;
            }
            $query->where('id', $boundary?->pointsToPreviousItems() ? '<' : '>', $batch->last()->id);
        } while (true);

        return new CursorPaginator($visible->take($limit + 1), $limit, $boundary, ['parameters' => ['id']]);
    }

    /**
     * Scope the query before testing names or content.
     *
     * @return ($type is 'documents' ? Builder<Document> : ($type is 'tasks' ? Builder<Task> : Builder<Channel>|Builder<Message>|Builder<User>))
     */
    private function matches(User $actor, Workspace $workspace, string $term, string $type): Builder
    {
        $channels = fn () => $this->scopes->readableChannels($actor, $workspace)->select('channels.id');
        [$query, $fields] = match ($type) {
            'users' => [User::query()->where(function (Builder $query) use ($workspace): void {
                $query->where(fn (Builder $agents) => $agents->where('type', 'agent')->where('workspace_id', $workspace->id))
                    ->orWhere(fn (Builder $humans) => $humans->where('type', 'human')
                        ->whereIn('id', $workspace->members()->select('users.id')->getQuery()));
            }), ['name', 'email']],
            'channels' => [$this->scopes->readableChannels($actor, $workspace), ['name', 'description']],
            'messages' => [Message::query()->whereIn('channel_id', $channels()), ['content']],
            'tasks' => [$this->work->tasks($actor, $workspace), ['title', 'description']],
            'documents' => [Document::forWorkspace($workspace), ['title', 'content']],
            default => throw new \LogicException('Unvalidated search resource type.'),
        };

        // Search terms are literal text, including SQL wildcard characters.
        $pattern = '%'.strtr($term, ['!' => '!!', '%' => '!%', '_' => '!_']).'%';

        return $query->where(function (Builder $match) use ($fields, $pattern): void {
            foreach ($fields as $field) {
                $match->orWhereRaw("lower({$field}) like lower(?) escape '!'", [$pattern]);
            }
        });
    }

    /**
     * Batch the document decisions to resolve inherited shares without per-row queries.
     *
     * @param  Collection<int, Document>  $documents
     * @return Collection<int, Document>
     */
    private function readableDocuments(User $actor, Workspace $workspace, Collection $documents): Collection
    {
        $decisions = $this->authorization->decideMany(
            $actor, 'document.read', $this->facts->documents($workspace, $documents), $workspace,
        );

        return $documents->filter(fn (Document $document): bool => ($decisions[(string) $document->id] ?? null)?->allowed() === true);
    }
}
