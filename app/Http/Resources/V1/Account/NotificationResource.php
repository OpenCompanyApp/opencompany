<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use App\Models\Notification;
use Illuminate\Http\Request;

/**
 * Notification summary used by HTTP and realtime. Actor details are limited to
 * fields needed to identify the sender. Legacy metadata stays internal.
 *
 * @mixin Notification
 */
class NotificationResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->id,
            'workspace_id' => (string) $this->workspace_id,
            'type' => $this->type,
            'title' => $this->title,
            'message' => $this->message,
            'is_read' => $this->is_read,
            'action_url' => $this->action_url,
            'actor' => $this->actor ? [
                'id' => (string) $this->actor->id,
                'name' => $this->actor->name,
                'avatar' => $this->actor->avatar,
            ] : null,
            'created_at' => self::timestamp($this->created_at),
        ];
    }
}
