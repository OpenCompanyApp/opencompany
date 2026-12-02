<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts a workspace participant identifier for a scoped parent event. */
class AddAttendeeRequest extends V1Request
{
    public function rules(): array
    {
        return ['user_id' => ['required', 'string', 'max:255']];
    }
}
