<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** A bounded atomic set of position changes with no duplicate targets. */
final class ReorderRequest extends V1Request
{
    public function rules(): array
    {
        $columns = $this->routeIs('api.v1.tables.columns.reorder');
        $items = $this->routeIs('api.v1.list-items.reorder');

        return [
            'positions' => ['required', 'array', 'list', 'max:100'],
            'positions.*' => ['required', $items ? 'array:id,position,status' : 'array:id,position'],
            'positions.*.id' => ['required', 'string', 'max:255', 'distinct', ...($columns ? ['uuid'] : [])],
            'positions.*.position' => ['required', 'integer', 'min:0', 'max:2147483647'],
            ...($items ? ['positions.*.status' => ['sometimes', 'required', 'string', 'max:50']] : []),
        ];
    }
}
