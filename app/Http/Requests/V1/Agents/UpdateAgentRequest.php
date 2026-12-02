<?php

namespace App\Http\Requests\V1\Agents;

use App\Http\Requests\V1\V1Request;
use Illuminate\Support\Str;

/** Partial edits to operator-owned agent settings. Omitted keys are preserved. */
class UpdateAgentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => 'sometimes|required|string|max:255',
            'brain' => 'sometimes|required|string|max:255',
            'status' => 'sometimes|required|in:idle,working,offline,awaiting_approval',
            'current_task' => 'sometimes|nullable|string',
            'must_wait_for_approval' => 'sometimes|boolean:strict',
            'manager_id' => 'sometimes|nullable|string|max:255',
            'sleeping_until' => ['sometimes', 'nullable', 'date', 'regex:/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,6})?Z$/D'],
            'sleeping_reason' => 'sometimes|nullable|string|max:500',
        ];
    }

    /** @return array<string, mixed> Keys used by the shared profile action. */
    public function changes(): array
    {
        $changes = [];
        foreach ($this->validated() as $key => $value) {
            $changes[Str::camel($key)] = $value;
        }

        return $changes;
    }
}
