<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts a multipart file capped by the installation upload limit. */
class UploadFileRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'file' => ['required', 'file', 'max:'.intdiv((int) config('api_v1.max_file_size_bytes'), 1024)],
            'folder_id' => ['nullable', 'string', 'max:255'],
            'disk_id' => ['nullable', 'string', 'max:255'],
        ];
    }
}
