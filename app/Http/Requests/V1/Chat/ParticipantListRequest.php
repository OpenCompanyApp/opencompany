<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\CursorRequest;

class ParticipantListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['type' => ['sometimes', 'required', 'in:human,agent']];
    }
}
