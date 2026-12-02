<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\CursorRequest;

/** Browse one directory or filter file metadata across a workspace. */
class ListFilesRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'scope' => ['sometimes', 'required', 'in:directory,workspace'],
            'folder_id' => ['sometimes', 'required', 'string', 'max:255', 'prohibited_if:scope,workspace'],
            'disk_id' => ['sometimes', 'required', 'string', 'max:255'],
            'kind' => ['sometimes', 'required', 'in:file,folder'],
            'search' => ['sometimes', 'required', 'string', 'max:255'],
            'mime_type' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
