<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\CursorRequest;

/** Keyset and optional message anchors for one readable channel. */
class MessageListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'before' => ['sometimes', 'required', 'string', 'max:255', 'prohibits:after'],
            'after' => ['sometimes', 'required', 'string', 'max:255'],
            'reply_to_id' => ['sometimes', 'required', 'string', 'max:255'],
            'pinned' => ['sometimes', 'required', 'in:true,false'],
        ];
    }
}
