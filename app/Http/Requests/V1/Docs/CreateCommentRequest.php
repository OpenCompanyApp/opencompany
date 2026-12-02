<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\V1Request;

/** Comment body and optional reply target; the service scopes the target ID. */
class CreateCommentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'content' => ['required', 'string', 'max:20000'],
            'parent_id' => ['nullable', 'string', 'max:255'],
        ];
    }
}
