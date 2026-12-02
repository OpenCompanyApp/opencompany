<?php

namespace App\Http\Requests\V1\Docs;

/** Changes editable fields and optionally captures an immutable before-image. */
class UpdateDocumentRequest extends DocumentPreconditionRequest
{
    public function rules(): array
    {
        return [
            'title' => ['sometimes', 'required', 'string', 'max:255'],
            'content' => ['nullable', 'string'],
            'content_format' => ['sometimes', 'required', 'in:html,markdown'],
            'parent_id' => ['nullable', 'string', 'max:255'],
            'color' => ['nullable', 'string', 'max:255'],
            'icon' => ['nullable', 'string', 'max:255'],
            'save_version' => ['sometimes', 'required', 'boolean:strict'],
            'change_description' => ['nullable', 'string', 'max:2000'],
        ];
    }
}
