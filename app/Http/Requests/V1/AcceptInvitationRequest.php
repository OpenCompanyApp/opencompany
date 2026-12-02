<?php

namespace App\Http\Requests\V1;

use App\Domain\Collaboration\Application\WorkspaceInvitations;
use Illuminate\Validation\Rules\Password;

/** Signed-in invitees need no body. A guest provides the new account credentials. */
class AcceptInvitationRequest extends V1Request
{
    public function authorize(WorkspaceInvitations $invitations): bool
    {
        // Invalid tokens are always 404, including guest requests with no body.
        $invitations->findActive((string) $this->route('token'));

        return true;
    }

    public function rules(): array
    {
        return $this->user('sanctum') !== null ? [] : [
            'name' => ['required', 'string', 'max:255'],
            'password' => ['required', 'string', 'confirmed', Password::defaults()],
            'password_confirmation' => ['required', 'string'],
        ];
    }
}
