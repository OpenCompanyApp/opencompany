<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Multipart table import constrained by the installation upload limit. */
final class ImportRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'format' => ['required', 'in:csv,json'],
            'file' => ['required', 'file', 'max:'.intdiv((int) config('api_v1.max_file_size_bytes'), 1024)],
        ];
    }
}
