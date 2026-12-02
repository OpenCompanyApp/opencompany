<?php

namespace App\Domain\Accounts\Application;

use App\Models\User;
use Illuminate\Auth\Events\PasswordReset;
use Illuminate\Support\Facades\Password;
use Illuminate\Support\Str;

/** Reuses the framework password broker and centralizes account changes after token validation. */
class PasswordRecovery
{
    /** @param array{email: string, password: string, password_confirmation: string, token: string} $credentials */
    public function reset(array $credentials): string
    {
        return Password::reset($credentials, function (User $user, string $password): void {
            $user->forceFill([
                'password' => $password,
                'remember_token' => Str::random(60),
            ])->save();

            event(new PasswordReset($user));
        });
    }
}
