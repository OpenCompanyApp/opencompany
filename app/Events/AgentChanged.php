<?php

namespace App\Events;

use App\Models\User;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

/** Signals a changed agent snapshot on the authorized workspace roster channel. */
class AgentChanged implements ShouldBroadcastNow
{
    public function __construct(private User $agent) {}

    public function broadcastAs(): string
    {
        return 'agent.updated';
    }

    public function broadcastOn(): PrivateChannel
    {
        return new PrivateChannel('workspace.'.$this->agent->workspace_id.'.agents');
    }

    /** @return array{id: string} */
    public function broadcastWith(): array
    {
        return ['id' => (string) $this->agent->id];
    }
}
