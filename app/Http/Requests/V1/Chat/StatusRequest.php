<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** Optional conversation scope for the chat status panel. */
class StatusRequest extends V1Request
{
    public function validationData(): array
    {
        return $this->query();
    }

    public function rules(): array
    {
        return ['channel_id' => ['sometimes', 'required', 'string', 'max:255']];
    }
}
