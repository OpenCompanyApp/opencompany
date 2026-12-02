<?php

namespace App\Http\Requests\V1;

/** Password confirmation for the current authenticated account. */
class PasswordRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'password' => ['required', 'string'],
        ];
    }
}
