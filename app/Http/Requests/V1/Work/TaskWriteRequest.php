<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** Public clients create manual tasks. Runtime dispatch context is server-owned. */
class TaskWriteRequest extends V1Request
{
    public function rules(): array
    {
        $create = $this->isMethod('POST');

        return [
            'title' => [$create ? 'required' : 'sometimes', 'required', 'string', 'max:255'],
            'description' => ['sometimes', 'nullable', 'string'],
            'type' => ['sometimes', 'required', 'in:ticket,request,analysis,content,research,custom'],
            'priority' => ['sometimes', 'required', 'in:low,normal,high,urgent'],
            'agent_id' => ['sometimes', 'nullable', 'string', 'max:255'],
            'channel_id' => ['sometimes', 'nullable', 'string', 'max:255'],
            'due_at' => ['sometimes', 'nullable', 'date', 'regex:/^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,6})?Z$/D'],
            'source' => ['missing'],
            'context' => ['missing'],
        ] + ($create ? [
            'parent_task_id' => ['sometimes', 'nullable', 'string', 'max:255'],
            'list_item_id' => ['sometimes', 'nullable', 'string', 'max:255'],
        ] : []);
    }
}
