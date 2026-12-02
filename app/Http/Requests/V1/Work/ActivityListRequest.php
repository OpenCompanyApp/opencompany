<?php

namespace App\Http\Requests\V1\Work;

/** Activity filters apply to each emitted event, including its own timestamp. */
class ActivityListRequest extends WorkCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'type' => ['sometimes', 'required', 'in:message,task_completed,task_started,task_failed,approval_needed,approval_granted,approval_rejected,agent_spawned'],
            'actor_id' => ['sometimes', 'required', 'string', 'max:255'],
            'since' => ['sometimes', 'required', 'date_format:Y-m-d'],
        ];
    }
}
