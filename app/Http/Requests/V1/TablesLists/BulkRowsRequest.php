<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Limits the number of row mutations that share one transaction. */
final class BulkRowsRequest extends V1Request
{
    public function rules(): array
    {
        return $this->routeIs('api.v1.tables.rows.bulk-create')
            ? [
                'rows' => ['required', 'array', 'list', 'max:100'],
                'rows.*' => ['required', 'array:data'],
                'rows.*.data' => ['present', 'array'],
            ]
            : [
                'row_ids' => ['required', 'array', 'list', 'max:100'],
                'row_ids.*' => ['required', 'uuid', 'distinct'],
            ];
    }
}
