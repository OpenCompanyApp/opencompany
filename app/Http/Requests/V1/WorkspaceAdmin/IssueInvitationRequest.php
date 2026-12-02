<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;
use App\Models\WorkspaceMember;
use Illuminate\Validation\Rule;

/** Validates a directed invitation and its optional role assignment. */
class IssueInvitationRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'email' => 'required|string|email|max:255',
            'role' => ['sometimes', 'required', Rule::in(WorkspaceMember::ROLES)],
        ];
    }
}
