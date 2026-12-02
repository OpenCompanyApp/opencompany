<?php

namespace App\Http\Resources\V1\Integrations;

use App\Domain\Ai\Codex\CodexTokenStore;
use App\Http\Resources\V1\V1Resource;
use App\Models\IntegrationSetting;
use Illuminate\Http\Request;

/** Installation OAuth status. Provider access and refresh tokens are excluded. */
class CodexConnectionResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        /** @var CodexTokenStore|null $token */
        $token = $this->resource;

        return [
            'authenticated' => $token !== null,
            'email' => $token?->email,
            'account_id' => $token?->account_id,
            'expires_at' => self::timestamp($token?->expires_at),
            'updated_at' => self::timestamp($token?->updated_at),
            'expired' => $token?->isExpired() ?? true,
            'models' => (object) (IntegrationSetting::getAvailableIntegrations()['codex']['models'] ?? []),
        ];
    }
}
