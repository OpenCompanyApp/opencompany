<?php

namespace App\Http\Requests\V1\Agents;

use App\Domain\Agents\Application\CreateAgentInput;
use App\Http\Requests\V1\V1Request;

/** Validates the input to agent provisioning before runtime side effects begin. */
class CreateAgentRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => 'required|string|max:255',
            'agent_type' => 'required|in:general,writer,analyst,creative,researcher,coder,coordinator,workspace_manager',
            'brain' => 'required|string|max:255',
            'current_task' => 'nullable|string',
            'is_ephemeral' => 'sometimes|boolean:strict',
            'manager_id' => 'nullable|string|max:255',
            'identity' => 'sometimes|array:identity,instructions,memory',
            'identity.identity' => 'nullable|string',
            'identity.instructions' => 'nullable|string',
            'identity.memory' => 'nullable|string',
        ];
    }

    /** Normalize enum and prompt-document names for the existing runtime. */
    public function agentInput(): CreateAgentInput
    {
        return new CreateAgentInput(
            name: $this->validated('name'),
            agentType: str_replace('_', '-', $this->validated('agent_type')),
            brain: $this->validated('brain'),
            task: $this->validated('current_task'),
            isEphemeral: $this->validated('is_ephemeral', false),
            managerId: $this->validated('manager_id'),
            identity: array_change_key_case(array_filter($this->validated('identity', []), 'is_string'), CASE_UPPER),
        );
    }
}
