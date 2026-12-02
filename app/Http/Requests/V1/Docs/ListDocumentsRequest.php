<?php

namespace App\Http\Requests\V1\Docs;

/** Filters the workspace tree without overloading root and all-descendant queries. */
class ListDocumentsRequest extends DocumentCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'parent_id' => ['sometimes', 'required', 'string', 'max:255'],
            'state' => ['sometimes', 'required', 'in:active,trashed'],
        ];
    }
}
