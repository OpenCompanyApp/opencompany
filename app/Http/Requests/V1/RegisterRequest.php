<?php

namespace App\Http\Requests\V1;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Api\V1\ApiProblem;
use App\Models\User;
use Illuminate\Validation\Rules\Password;

/** Human account registration shared with first setup. */
class RegisterRequest extends V1Request
{
    public function authorize(HumanAccounts $accounts): bool
    {
        if (! $accounts->registrationOpen()) {
            throw new ApiProblem(403, 'registration_closed', 'Registration is invite-only.');
        }

        return true;
    }

    public function rules(): array
    {
        return [
            'name' => ['required', 'string', 'max:255'],
            'email' => ['required', 'string', 'lowercase', 'email', 'max:255', 'unique:'.User::class],
            'password' => ['required', 'string', 'confirmed', Password::defaults()],
            'password_confirmation' => ['required', 'string'],
        ];
    }
}
