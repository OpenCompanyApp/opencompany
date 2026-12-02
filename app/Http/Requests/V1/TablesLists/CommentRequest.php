<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** A comment can optionally reply to a top-level comment of the same item. */
final class CommentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'content' => ['required', 'string', 'max:65000'],
            'parent_id' => ['nullable', 'string', 'max:255'],
        ];
    }
}
