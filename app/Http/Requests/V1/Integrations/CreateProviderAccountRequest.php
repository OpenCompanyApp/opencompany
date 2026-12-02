<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Creates an empty named slot that can be configured through provider settings. */
class CreateProviderAccountRequest extends V1Request
{
    public function rules(): array
    {
        return ['alias' => ['required', 'string', 'max:32', 'regex:/^[a-z0-9_]+$/D']];
    }
}
