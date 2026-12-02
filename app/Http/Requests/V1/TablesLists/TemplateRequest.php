<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Template fields. The authenticated actor is the creator. */
final class TemplateRequest extends V1Request
{
    public function rules(): array
    {
        $presence = $this->isMethod('POST') ? 'required' : 'sometimes';

        return [
            'name' => [$presence, 'required', 'string', 'max:255'],
            'description' => ['nullable', 'string'],
            'default_title' => [$presence, 'required', 'string', 'max:255'],
            'default_description' => ['nullable', 'string'],
            'default_priority' => ['sometimes', ItemRequest::PRIORITY],
            'default_assignee_id' => ['nullable', 'string', 'max:255'],
            'estimated_cost' => ['nullable', 'numeric', 'min:0', 'max:9999999999.99', 'decimal:0,2'],
            'tags' => ['nullable', 'array', 'list', 'max:100'],
            'tags.*' => ['required', 'string', 'max:255'],
            'is_active' => ['sometimes', 'boolean'],
        ];
    }
}
