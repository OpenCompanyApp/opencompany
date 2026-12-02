<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

class ImportCalendarUrlRequest extends V1Request
{
    public function rules(): array
    {
        return ['url' => ['required', 'string', 'url:http,https', 'max:2048']];
    }
}
