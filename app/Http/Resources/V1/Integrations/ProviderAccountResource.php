<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\IntegrationSetting;
use Illuminate\Http\Request;

/** Public metadata about an account slot. Configuration is a separate resource. */
class ProviderAccountResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var IntegrationSetting $setting */
        $setting = $this->resource;

        return [
            'id' => (string) $setting->id,
            'alias' => $setting->account_alias,
            'enabled' => $setting->enabled,
            'configured' => $setting->hasValidConfig(),
            'is_default' => $setting->is_default,
        ];
    }
}
