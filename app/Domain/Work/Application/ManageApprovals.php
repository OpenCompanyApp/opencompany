<?php

namespace App\Domain\Work\Application;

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
                ->orWhereHas('requester', fn ($actor) => $this->actors->constrain($actor)->whereLike('name', '%'.$search.'%'))));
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

    /** @param array<string, mixed> $data Validated fields from a human client. */
    public function create(array $data): ApprovalRequest
    {
        $requester = User::query()
            ->where('id', $data['requester_id'])
            ->where('type', 'agent')
            ->where('workspace_id', workspace()->id)
            ->firstOrFail();

        $channel = Channel::query()
            ->where('id', $data['channel_id'])
            ->where('workspace_id', workspace()->id)
            ->firstOrFail();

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
