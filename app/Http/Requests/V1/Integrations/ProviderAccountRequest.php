<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Selects a named credential using a URL-safe, non-secret alias. */
class ProviderAccountRequest extends V1Request
{
    public function rules(): array
    {
        return ['account' => ['sometimes', 'required', 'string', 'max:32', 'regex:/^[a-z0-9_]+$/D']];
    }

    public function validationData(): array
    {
        return $this->query();
    }
}
