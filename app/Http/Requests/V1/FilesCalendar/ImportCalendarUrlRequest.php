<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts the location of a public calendar. Network targets are checked by the fetcher. */
class ImportCalendarUrlRequest extends V1Request
{
    public function rules(): array
    {
        return ['url' => ['required', 'string', 'url:http,https', 'max:2048']];
    }
}
