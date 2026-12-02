<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\V1Request;

/** Validates document metadata, content and initial sharing targets. */
class CreateDocumentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'title' => ['required', 'string', 'max:255'],
            'content' => ['nullable', 'string'],
            'content_format' => ['sometimes', 'required', 'in:html,markdown'],
            'parent_id' => ['nullable', 'string', 'max:255'],
            'is_folder' => ['sometimes', 'required', 'boolean:strict'],
            'color' => ['nullable', 'string', 'max:255'],
            'icon' => ['nullable', 'string', 'max:255'],
            'viewer_ids' => ['sometimes', 'array', 'list', 'max:100'],
            'viewer_ids.*' => ['required', 'string', 'max:255', 'distinct'],
            'editor_ids' => ['sometimes', 'array', 'list', 'max:100'],
            'editor_ids.*' => ['required', 'string', 'max:255', 'distinct'],
        ];
    }
}
