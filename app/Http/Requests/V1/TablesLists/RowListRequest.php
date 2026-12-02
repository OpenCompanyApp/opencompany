<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\CursorRequest;

/** Cursor pagination, optional text search and an explicit live or trashed scope. */
final class RowListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'search' => ['sometimes', 'required', 'string', 'max:255'],
            'state' => ['sometimes', 'required', 'in:live,trashed'],
        ];
    }
}
