<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\CursorRequest;

/** Limits the key index to active rows unless explicitly requested. */
class GatewayKeyListRequest extends CursorRequest
{
    public function rules(): array
    {
        return [
            ...parent::rules(),
            'include_revoked' => ['sometimes', 'required', 'in:true,false,1,0'],
        ];
    }
}
