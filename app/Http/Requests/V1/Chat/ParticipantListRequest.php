<?php

namespace App\Http\Requests\V1\Chat;

/** Filters for human and agent discovery in the path workspace. */
class ParticipantListRequest extends ChatCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['type' => ['sometimes', 'required', 'in:human,agent']];
    }
}
