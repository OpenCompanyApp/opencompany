<?php

namespace App\Http\Requests\V1\Work;

/** Filters public root tasks. Multiple statuses arrive as a comma-separated value. */
class TaskListRequest extends WorkCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'status' => ['sometimes', 'required', 'regex:/^(?:(?:pending|active|paused|completed|failed|cancelled),)*(?:pending|active|paused|completed|failed|cancelled)$/D', 'max:63'],
            'agent_id' => ['sometimes', 'required', 'string', 'max:255'],
            'requester_id' => ['sometimes', 'required', 'string', 'max:255'],
            'channel_id' => ['sometimes', 'required', 'string', 'max:255'],
            'type' => ['sometimes', 'required', 'in:ticket,request,analysis,content,research,custom'],
            'priority' => ['sometimes', 'required', 'in:low,normal,high,urgent'],
            'source' => ['sometimes', 'required', 'string', 'max:255'],
            'search' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
