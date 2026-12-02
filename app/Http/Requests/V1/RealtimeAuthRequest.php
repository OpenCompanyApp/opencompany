<?php

namespace App\Http\Requests\V1;

/** The two fields signed by Reverb for a guarded Pusher channel. */
class RealtimeAuthRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'socket_id' => ['required', 'string', 'max:100', 'regex:/^[0-9]+\.[0-9]+$/D'],
            'channel_name' => ['required', 'string', 'max:200', 'regex:/^(?:private|presence)-[a-zA-Z0-9_.-]+$/D'],
        ];
    }
}
