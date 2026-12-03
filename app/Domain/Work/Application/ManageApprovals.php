<?php

namespace App\Domain\Work\Application;

use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Str;

/** Workspace approval reads and creation of human-authored requests with no executable context. */
class ManageApprovals
{
    // Pending tool approvals have no deadline. Purge approvals become
    // expired at read time even if the scheduled sweep is delayed.
    private const EFFECTIVE_STATUS = "CASE WHEN status = 'pending' AND expires_at <= ? THEN 'expired' ELSE status END";

    public function __construct(private WorkspaceActors $actors, private WorkVisibility $visibility) {}

    /** @return Builder<ApprovalRequest> */
    public function query(User $actor, ?string $status = null, ?string $search = null, ?string $type = null, ?Workspace $tenant = null): Builder
    {
        $tenant ??= workspace();

        return $this->visibility->approvals($actor, $tenant)->with([
            'requester' => fn ($relation) => $this->actors->constrain($relation->getQuery(), $tenant),
            'decisionActor',
            'respondedBy' => fn ($relation) => $this->actors->constrain($relation->getQuery(), $tenant),
        ])
            ->when($status !== null, fn ($query) => $query->whereRaw('('.self::EFFECTIVE_STATUS.') = ?', [now(), $status]))
            ->when($type !== null, fn ($query) => $query->where('type', $type))
            ->when($search !== null, fn ($query) => $query->where(fn ($match) => $match
                ->whereLike('title', '%'.$search.'%')
                ->orWhereLike('description', '%'.$search.'%')
                ->orWhereIn('requester_id', $this->actors->constrain(User::query(), $tenant)->whereLike('name', '%'.$search.'%')->select('users.id'))));
    }

    /** @return array{total: int, pending: int, partially_approved: int, approved: int, rejected: int, expired: int} */
    public function counts(User $actor): array
    {
        $byStatus = $this->visibility->approvals($actor, workspace())->selectRaw(self::EFFECTIVE_STATUS.' as effective_status, count(*) as count', [now()])
            ->groupBy('effective_status')->pluck('count', 'effective_status');

        return [
            'total' => (int) $byStatus->sum(),
            'pending' => (int) ($byStatus['pending'] ?? 0),
            'partially_approved' => 0,
            'approved' => (int) ($byStatus['approved'] ?? 0),
            'rejected' => (int) ($byStatus['rejected'] ?? 0),
            'expired' => (int) ($byStatus['expired'] ?? 0),
        ];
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

    /**
     * Resolve both requested targets before creating an approval or serving a
     * request replay. A hidden channel and an unknown channel look alike.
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

        $channel = $this->visibility->channels($actor, workspace())
            ->findOrFail($data['channel_id']);

        return [$requester, $channel];
    }
}
