<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** One reaction value supplied by the actor. */
class CreateReactionRequest extends V1Request
{
    public function rules(): array
    {
        return ['emoji' => ['required', 'string', 'max:64']];
    }
}
