<?php

namespace App\Http\Requests\V1;

use Illuminate\Validation\Rules\Password;

/** Password broker inputs, including the single-use token from the email. */
class ResetPasswordRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'token' => ['required', 'string', 'max:255'],
            'email' => ['required', 'string', 'email', 'max:255'],
            'password' => ['required', 'string', 'confirmed', Password::defaults()],
            'password_confirmation' => ['required', 'string'],
        ];
    }
}
