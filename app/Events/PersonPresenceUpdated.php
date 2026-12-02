<?php

namespace App\Events;

use App\Models\User;
use Illuminate\Broadcasting\PresenceChannel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

/** Presence metadata for the member-only roster across the person's workspaces. */
class PersonPresenceUpdated implements ShouldBroadcastNow
{
    public function __construct(private User $person) {}

    public function broadcastAs(): string
    {
        return 'person.presence_updated';
    }

    /** @return list<PresenceChannel> */
    public function broadcastOn(): array
    {
        return $this->person->workspaces()->pluck('workspaces.id')->map(
            fn ($workspaceId) => new PresenceChannel('workspace.'.$workspaceId.'.online'),
        )->values()->all();
    }

    /** @return array{user: array{id: string, name: string, presence: string|null}} */
    public function broadcastWith(): array
    {
        return ['user' => [
            'id' => (string) $this->person->id,
            'name' => $this->person->name,
            'presence' => $this->person->presence,
        ]];
    }
}
