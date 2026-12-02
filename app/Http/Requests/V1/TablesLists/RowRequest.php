<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Row data is a column-ID map. PATCH merges changed cells unless replace is explicit. */
final class RowRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'data' => ['present', 'array'],
            ...($this->isMethod('PATCH') ? ['replace' => ['sometimes', 'boolean']] : []),
        ];
    }
}
