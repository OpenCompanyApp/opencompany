<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Public gateway exposure settings are independent of bearer key metadata. */
class GatewaySettingsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'enabled' => (bool) $this->resource['enabled'],
            'enabled_models' => array_values($this->resource['enabled_models']),
        ];
    }
}
