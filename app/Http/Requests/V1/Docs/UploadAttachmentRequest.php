<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\V1Request;
use Illuminate\Validation\Rules\File;

/** Uploads one binary file, bounded by the advertised installation limit. */
class UploadAttachmentRequest extends V1Request
{
    public function rules(): array
    {
        return ['file' => ['required', File::default()->max((int) floor(config('api_v1.max_file_size_bytes') / 1024))]];
    }
}
