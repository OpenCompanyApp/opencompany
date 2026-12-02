<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts the optional display name of a personal subscription. */
class CalendarFeedRequest extends V1Request
{
    public function rules(): array
    {
        return ['name' => ['sometimes', 'required', 'string', 'max:255']];
    }
}
