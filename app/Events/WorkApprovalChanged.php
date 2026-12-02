<?php

namespace App\Events;

use App\Models\ApprovalRequest;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Contracts\Events\ShouldDispatchAfterCommit;

/** Identifies an approval to refresh through the viewer's authorized API. */
class WorkApprovalChanged implements ShouldBroadcast, ShouldDispatchAfterCommit
{
    private array $approval;

    public function __construct(ApprovalRequest $approval, private string $action)
    {
        $this->approval = [
            'id' => (string) $approval->id,
            'workspace_id' => $approval->workspace_id,
            'status' => $approval->status,
        ];
    }

    public function broadcastOn(): array
    {
        return [new PrivateChannel('workspace.'.$this->approval['workspace_id'].'.approvals')];
    }

    public function broadcastAs(): string
    {
        return 'approval.updated';
    }

    public function broadcastWith(): array
    {
        return ['action' => $this->action, 'approval' => $this->approval];
    }
}
