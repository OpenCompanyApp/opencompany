<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

class ImportCalendarFileRequest extends V1Request
{
    public function rules(): array
    {
        return ['file' => ['required', 'file', 'extensions:ics,txt', 'max:2048']];
    }
}
