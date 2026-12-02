<?php

namespace App\Http\Requests\V1;

/** Login credentials and optional remember-me preference. */
class LoginRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'email' => ['required', 'string', 'email', 'max:255'],
            'password' => ['required', 'string'],
            'remember' => ['sometimes', 'boolean:strict'],
        ];
    }
}
