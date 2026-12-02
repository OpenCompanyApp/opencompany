<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** A saved grid, kanban, gallery or calendar view and its column references. */
final class ViewRequest extends V1Request
{
    public function rules(): array
    {
        $presence = $this->isMethod('POST') ? 'required' : 'sometimes';

        return [
            'name' => [$presence, 'required', 'string', 'max:255'],
            'type' => [$presence, 'required', 'in:grid,kanban,gallery,calendar'],
            'hidden_columns' => ['nullable', 'array', 'list'],
            'hidden_columns.*' => ['required', 'uuid', 'distinct'],
            'filters' => ['nullable', 'array', 'list'],
            'filters.*' => ['required', 'array'],
            'sorts' => ['nullable', 'array', 'list'],
            'sorts.*' => ['required', 'array:column_id,direction'],
            'sorts.*.column_id' => ['required', 'uuid'],
            'sorts.*.direction' => ['required', 'in:asc,desc'],
            'config' => ['nullable', 'array:group_by_column_id,date_column_id,title_column_id'],
            'config.*' => ['nullable', 'uuid'],
        ];
    }
}
