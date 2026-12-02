<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\AiGatewayApiKey;
use Illuminate\Http\Request;

/** Lists key metadata only. The hash and plaintext are both excluded. */
class GatewayKeyResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var AiGatewayApiKey $key */
        $key = $this->resource;

        return [
            'id' => (string) $key->id,
            'name' => $key->name,
            'masked_key' => $key->masked_key,
            'scopes' => $key->normalizedScopes(),
            'created_by_user_id' => $key->created_by_user_id === null ? null : (string) $key->created_by_user_id,
            'last_used_at' => self::timestamp($key->last_used_at),
            'expires_at' => self::timestamp($key->expires_at),
            'revoked_at' => self::timestamp($key->revoked_at),
            'created_at' => self::timestamp($key->created_at),
        ];
    }
}
