<?php

namespace App\Events;

use App\Models\ApprovalRequest;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Contracts\Events\ShouldDispatchAfterCommit;

/** Identifies an approval to refresh through the viewer's authorized API. */
class WorkApprovalChanged implements ShouldBroadcast, ShouldDispatchAfterCommit
{
    private string $workspaceId;

    public function __construct(ApprovalRequest $approval)
    {
        $this->workspaceId = (string) $approval->workspace_id;
    }

    /** @return list<PrivateChannel> */
    public function broadcastOn(): array
    {
        return [new PrivateChannel('workspace.'.$this->workspaceId.'.approvals')];
    }

    public function broadcastAs(): string
    {
        return 'approval.updated';
    }

    /** @return array{refresh: true} */
    public function broadcastWith(): array
    {
        // Workspace subscribers may have different channel memberships.
        // Leave all record identifiers, status and content to authorized reads.
        return ['refresh' => true];
    }
}
