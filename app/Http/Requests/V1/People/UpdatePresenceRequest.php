<?php

namespace App\Http\Requests\V1\People;

use App\Http\Requests\V1\V1Request;

/** Presence is a self-reported state and heartbeat. */
class UpdatePresenceRequest extends V1Request
{
    public function rules(): array
    {
        return ['presence' => 'required|in:online,away,busy,offline'];
    }
}
