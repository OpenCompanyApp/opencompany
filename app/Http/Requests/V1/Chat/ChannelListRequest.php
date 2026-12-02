<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\CursorRequest;

/** Filters for the readable channel list in the path workspace. */
class ChannelListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'type' => ['sometimes', 'required', 'in:public,private,dm,external'],
            'provider' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
