<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Updates only workspace gateway exposure, separately from key scopes. */
class GatewaySettingsRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'enabled' => ['required', 'boolean'],
            'enabled_models' => ['present', 'array', 'list'],
            'enabled_models.*' => ['required', 'string'],
        ];
    }
}
