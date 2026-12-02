<?php

namespace App\Http\Requests\V1;

/** Email submitted to the password broker. */
class ForgotPasswordRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'email' => ['required', 'string', 'email', 'max:255'],
        ];
    }
}
