<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

class CalendarFeedRequest extends V1Request
{
    public function rules(): array
    {
        return ['name' => ['sometimes', 'required', 'string', 'max:255']];
    }
}
