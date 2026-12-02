<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** Multipart staging validation before any storage write. */
class UploadAttachmentRequest extends V1Request
{
    public function rules(): array
    {
        return ['file' => ['required', 'file', 'max:'.intdiv((int) config('api_v1.max_file_size_bytes'), 1024)]];
    }
}
