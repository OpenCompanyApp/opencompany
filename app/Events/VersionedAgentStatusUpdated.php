<?php

namespace App\Events;

use App\Models\User;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

/** A display-safe status snapshot on the authorized workspace roster channel. */
class VersionedAgentStatusUpdated implements ShouldBroadcastNow
{
    public function __construct(private User $agent) {}

    public function broadcastAs(): string
    {
        return 'agent.status.updated';
    }

    public function broadcastOn(): PrivateChannel
    {
        return new PrivateChannel('workspace.'.$this->agent->workspace_id.'.agents');
    }

    /** @return array{id: string, status: string|null, current_task: string|null} */
    public function broadcastWith(): array
    {
        return [
            'id' => (string) $this->agent->id,
            'status' => $this->agent->status,
            'current_task' => $this->agent->current_task,
        ];
    }
}
