<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** The stable slug is assigned at creation. A later name edit preserves it. */
final class StatusRequest extends V1Request
{
    public function validationData(): array
    {
        return $this->isMethod('DELETE') ? $this->query() : parent::validationData();
    }

    public function rules(): array
    {
        if ($this->isMethod('DELETE')) {
            return ['replacement_status' => ['sometimes', 'required', 'string', 'max:50']];
        }
        $presence = $this->isMethod('POST') ? 'required' : 'sometimes';

        return [
            'name' => [$presence, 'required', 'string', 'max:50'],
            'icon' => [$presence, 'required', 'string', 'max:50'],
            'color' => [$presence, 'required', 'string', 'max:30'],
            'is_done' => ['sometimes', 'boolean'],
            ...($this->isMethod('PATCH') ? ['is_default' => ['sometimes', 'boolean']] : []),
        ];
    }
}
