<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** Input to a task lifecycle command. */
class TaskTransitionRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'action' => ['required', 'in:start,pause,resume,complete,fail,cancel'],
            'reason' => ['prohibited_unless:action,fail', 'nullable', 'string'],
            'result' => ['prohibited_unless:action,complete', 'nullable', 'array'],
        ];
    }
}
