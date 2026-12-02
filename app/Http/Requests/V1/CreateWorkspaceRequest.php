<?php

namespace App\Http\Requests\V1;

/** Workspace attributes an owner may set at creation. */
class CreateWorkspaceRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => ['required', 'string', 'max:255'],
            'slug' => ['sometimes', 'required', 'string', 'max:255', 'regex:/^[a-z0-9]+(?:-[a-z0-9]+)*$/D'],
            'icon' => ['sometimes', 'required', 'string', 'max:100'],
            'color' => ['sometimes', 'required', 'string', 'max:100'],
        ];
    }
}
