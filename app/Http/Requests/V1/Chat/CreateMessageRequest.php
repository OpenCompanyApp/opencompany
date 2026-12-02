<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** Content, same-channel reply and owned staged attachment IDs. */
class CreateMessageRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'content' => ['present', 'required_without:attachment_ids', 'nullable', 'string', 'max:100000'],
            'reply_to_id' => ['nullable', 'string', 'max:255'],
            'attachment_ids' => ['sometimes', 'array', 'list', 'max:10'],
            'attachment_ids.*' => ['required', 'string', 'max:255', 'distinct:strict'],
        ];
    }
}
