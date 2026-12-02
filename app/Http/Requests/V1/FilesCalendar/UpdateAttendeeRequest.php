<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts an RSVP value for the attendee on the scoped parent event. */
class UpdateAttendeeRequest extends V1Request
{
    public function rules(): array
    {
        return ['status' => ['required', 'in:pending,accepted,declined,tentative']];
    }
}
