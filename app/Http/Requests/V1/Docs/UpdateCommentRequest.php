<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\V1Request;

/** Edits a comment or changes its resolved state. */
class UpdateCommentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'content' => ['required_without:resolved', 'string', 'max:20000'],
            'resolved' => ['required_without:content', 'boolean:strict'],
        ];
    }
}
