<?php

namespace App\Http\Requests\V1\Account;

use App\Http\Requests\V1\V1Request;

/** An inbox owner may change only the read flag. */
class UpdateNotificationRequest extends V1Request
{
    public function rules(): array
    {
        return ['is_read' => ['required', 'boolean:strict']];
    }
}
