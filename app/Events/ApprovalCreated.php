<?php

namespace App\Events;

use App\Models\ApprovalRequest;
use Illuminate\Broadcasting\InteractsWithSockets;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcast;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

class ApprovalCreated implements ShouldBroadcast
{
    use Dispatchable, InteractsWithSockets, SerializesModels;

    public function __construct(
        public ApprovalRequest $approval
    ) {}

    public function broadcastOn(): array
    {
        return [new PrivateChannel('workspace.'.$this->approval->workspace_id.'.approvals')];
    }

    /** @return array{refresh: true} */
    public function broadcastWith(): array
    {
        // Workspace subscribers may have different channel memberships.
        // Leave all record identifiers, status and content to authorized reads.
        return ['refresh' => true];
    }
}
