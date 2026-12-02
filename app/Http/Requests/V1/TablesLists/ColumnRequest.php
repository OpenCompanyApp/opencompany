<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Validates the writable columns fields independently of the resolved table. */
final class ColumnRequest extends V1Request
{
    public const TYPE = 'in:text,number,date,select,multiselect,checkbox,url,email,user,attachment';

    public function rules(): array
    {
        $presence = $this->isMethod('POST') ? 'required' : 'sometimes';

        return [
            'name' => [$presence, 'required', 'string', 'max:255'],
            'type' => [$presence, 'required', self::TYPE],
            'options' => ['nullable', 'array'],
            'required' => ['sometimes', 'boolean'],
            ...($this->isMethod('PATCH') ? ['order' => ['sometimes', 'integer', 'min:0', 'max:2147483647']] : []),
        ];
    }
}
