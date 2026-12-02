<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\TelegramIntegrationProfile;
use Illuminate\Http\Request;

/** Bot diagnostics without raw provider responses or webhook proof material. */
class TelegramProfileResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var TelegramIntegrationProfile|null $profile */
        $profile = $this->resource;
        $url = $profile?->webhook_url;
        if ($url !== null && (parse_url($url, PHP_URL_QUERY) !== null || parse_url($url, PHP_URL_USER) !== null)) {
            $url = null;
        }

        return [
            'bot_id' => $profile?->bot_id === null ? null : (string) $profile->bot_id,
            'bot_username' => $profile?->bot_username,
            'webhook_url' => $url,
            'health_status' => $profile?->health_status,
            'command_sync_status' => $profile?->command_sync_status,
            'profile_sync_status' => $profile?->profile_sync_status,
            'pending_update_count' => $profile?->pending_update_count === null ? null : (int) $profile->pending_update_count,
            'last_health_checked_at' => self::timestamp($profile?->getAttribute('last_health_checked_at')),
        ];
    }
}
