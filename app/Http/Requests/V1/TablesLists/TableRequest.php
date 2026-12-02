<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Table metadata and optional initial columns. */
final class TableRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => [...($this->isMethod('PATCH') ? ['sometimes'] : []), 'required', 'string', 'max:255'],
            'description' => ['nullable', 'string'],
            'icon' => ['nullable', 'string', 'max:255'],
            ...($this->isMethod('POST') ? [
                'columns' => ['sometimes', 'array', 'list', 'max:100'],
                'columns.*' => ['required', 'array:name,type,options,required'],
                'columns.*.name' => ['required', 'string', 'max:255'],
                'columns.*.type' => ['sometimes', ColumnRequest::TYPE],
                'columns.*.options' => ['nullable', 'array'],
                'columns.*.required' => ['sometimes', 'boolean'],
            ] : []),
        ];
    }
}
