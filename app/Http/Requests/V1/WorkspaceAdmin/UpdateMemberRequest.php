<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;
use App\Models\WorkspaceMember;
use Illuminate\Validation\Rule;

/** A membership patch can change its assigned role only. */
class UpdateMemberRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return ['role' => ['required', Rule::in(WorkspaceMember::ROLES)]];
    }
}
