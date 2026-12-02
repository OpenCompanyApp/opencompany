<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\CursorRequest;

/** Validates the query used by both semantic and fallback content search. */
class SearchDocumentsRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['query' => ['required', 'string', 'min:2', 'max:255']];
    }
}
