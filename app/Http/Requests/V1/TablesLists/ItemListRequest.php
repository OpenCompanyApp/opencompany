<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\CursorRequest;

/** Query filters for workspace list items. */
final class ItemListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'state' => ['sometimes', 'required', 'in:live,trashed'],
            'kind' => ['sometimes', 'required', 'in:project,item'],
            'parent_id' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
