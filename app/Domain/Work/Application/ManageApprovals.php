<?php

namespace App\Domain\Work\Application;

use App\Domain\Chat\Application\Channels;

use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\User;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Str;

/** Workspace approval reads and creation of human-authored requests with no executable context. */
class ManageApprovals
{
    public function __construct(private WorkspaceActors $actors) {}

    /** @return Builder<ApprovalRequest> */
    public function query(?string $status = null, ?string $search = null, ?string $type = null): Builder
    {
        return ApprovalRequest::forWorkspace()->with([
            'requester' => fn ($relation) => $this->actors->constrain($relation->getQuery()),
            'respondedBy' => fn ($relation) => $this->actors->constrain($relation->getQuery()),
        ])
            ->when($status !== null, fn ($query) => $query->where('status', $status))
            ->when($type !== null, fn ($query) => $query->where('type', $type))
            ->when($search !== null, fn ($query) => $query->where(fn ($match) => $match
                ->whereLike('title', '%'.$search.'%')
                ->orWhereLike('description', '%'.$search.'%')
                ->orWhereIn('requester_id', $this->actors->query()->whereLike('name', '%'.$search.'%')->select('users.id'))));
    }

    /** @return array{total: int, pending: int, approved: int, rejected: int} */
    public function counts(): array
    {
        $byStatus = ApprovalRequest::forWorkspace()->selectRaw('status, count(*) as count')
            ->groupBy('status')->pluck('count', 'status');

        return [
            'total' => (int) $byStatus->sum(),
            'pending' => (int) ($byStatus['pending'] ?? 0),
            'approved' => (int) ($byStatus['approved'] ?? 0),
            'rejected' => (int) ($byStatus['rejected'] ?? 0),
        ];
    }

    /**
     * Resolve the requester and authorize the channel on every attempt,
     * including attempts that can replay a stored approval response.
     *
     * @param  array<string, mixed>  $data
     * @return array{User, Channel}
     */
    public function resolveCreateReferences(User $actor, array $data): array
    {
        $requester = User::query()
            ->where('id', $data['requester_id'])
            ->where('type', 'agent')
            ->where('workspace_id', workspace()->id)
            ->firstOrFail();

        return [$requester, app(Channels::class)->resolve($actor, $data['channel_id'])];
    }

    /** @param array<string, mixed> $data Validated fields from a human client. */
    public function create(User $actor, array $data): ApprovalRequest
    {
        [$requester, $channel] = $this->resolveCreateReferences($actor, $data);

        $approval = ApprovalRequest::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => workspace()->id,
            'type' => $data['type'],
            'title' => $data['title'],
            'description' => $data['description'] ?? '',
            'requester_id' => $requester->id,
            'channel_id' => $channel->id,
            'amount' => $data['amount'] ?? null,
            'status' => 'pending',
            'tool_execution_context' => null,
        ]);

        return $approval->load(['requester', 'channel']);
    }
}
