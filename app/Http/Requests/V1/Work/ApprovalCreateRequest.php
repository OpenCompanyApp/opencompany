<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** Descriptive approval requests never carry executable context from a client. */
class ApprovalCreateRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'type' => ['required', 'in:budget,action,spawn,access'],
            'title' => ['required', 'string', 'max:255'],
            'description' => ['nullable', 'string'],
            'requester_id' => ['required', 'string', 'max:255'],
            'channel_id' => ['required', 'string', 'max:255'],
            'amount' => ['nullable', 'numeric', 'between:-99999999.99,99999999.99'],
            'tool_execution_context' => ['prohibited'],
        ];
    }
}
