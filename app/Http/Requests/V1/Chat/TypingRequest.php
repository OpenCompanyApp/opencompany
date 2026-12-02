<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** Typing is a short-lived channel signal and accepts a JSON boolean. */
class TypingRequest extends V1Request
{
    public function rules(): array
    {
        return ['is_typing' => ['required', 'boolean:strict']];
    }
}
