<?php

namespace App\Http\Requests\V1;

use Illuminate\Validation\Rules\Password;

/** Password change authorized against the current account password. */
class ChangePasswordRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'current_password' => ['required', 'string', 'current_password'],
            'password' => ['required', 'string', 'confirmed', Password::defaults()],
            'password_confirmation' => ['required', 'string'],
        ];
    }
}
