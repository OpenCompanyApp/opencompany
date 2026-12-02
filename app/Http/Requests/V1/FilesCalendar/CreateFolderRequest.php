<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts a folder name and optional destination within the workspace. */
class CreateFolderRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => ['required', 'string', 'max:255', 'not_regex:~[/\\\\]~', 'not_in:.,..'],
            'folder_id' => ['nullable', 'string', 'max:255'],
            'disk_id' => ['nullable', 'string', 'max:255'],
        ];
    }
}
