<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;
use App\Models\Workspace;
use Illuminate\Validation\Rule;

/** Validates the writable workspace profile and the nullable preset override. */
class UpdateWorkspaceProfileRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'name' => 'sometimes|required|string|max:255',
            'slug' => ['sometimes', 'required', 'string', 'max:255', 'regex:/^[a-z0-9]+(?:-[a-z0-9]+)*$/D'],
            'icon' => 'sometimes|required|string|max:100',
            'color' => 'sometimes|required|string|max:100',
            'governance_preset' => ['sometimes', 'nullable', Rule::in(Workspace::GOVERNANCE_PRESETS)],
        ];
    }
}
