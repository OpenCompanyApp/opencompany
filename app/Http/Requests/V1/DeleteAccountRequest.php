<?php

namespace App\Http\Requests\V1;

/** Account deletion authorized against the current account password. */
class DeleteAccountRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'password' => ['required', 'string', 'current_password'],
        ];
    }
}
