<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts file metadata changes without reading, writing or replacing the stored bytes. */
class UpdateFileRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => ['sometimes', 'required', 'string', 'max:255', 'not_regex:~[/\\\\]~', 'not_in:.,..'],
            'folder_id' => ['sometimes', 'nullable', 'string', 'max:255'],
            'description' => ['sometimes', 'nullable', 'string'],
        ];
    }
}
