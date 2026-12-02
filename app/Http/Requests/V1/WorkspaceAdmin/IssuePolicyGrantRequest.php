<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;
use App\Models\PolicyGrant;
use Illuminate\Validation\Rule;

/** Validates exact tool slugs and the identifiers needed by each grant scope. */
class IssuePolicyGrantRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'tool_slug' => 'required|string|max:200|not_regex:/\*/',
            'scope' => ['required', Rule::in(PolicyGrant::SCOPES)],
            'run_id' => 'required_if:scope,run|prohibited_unless:scope,run|nullable|uuid',
            'task_id' => 'required_if:scope,task|prohibited_unless:scope,task|nullable|uuid',
            'expires_at' => 'required_if:scope,until|prohibited_unless:scope,until|nullable|date|after:now',
            'reason' => 'sometimes|nullable|string|max:500',
        ];
    }
}
