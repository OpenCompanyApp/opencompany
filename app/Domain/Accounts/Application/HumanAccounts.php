<?php

namespace App\Domain\Accounts\Application;

use App\Models\User;
use App\Models\Workspace;
use App\Services\HumanAvatarService;
use Illuminate\Auth\Events\Registered;
use Illuminate\Support\Str;

/** Owns human account attributes and post-creation effects shared by the entry points. */
class HumanAccounts
{
    public function __construct(private readonly HumanAvatarService $avatars) {}

    public function setupRequired(): bool
    {
        return User::query()->where('type', 'human')->doesntExist();
    }

    public function registrationOpen(): bool
    {
        return Workspace::query()->doesntExist();
    }

    /** Persist an account inside the caller's transaction, without sending mail or writing files. */
    public function create(string $name, string $email, string $password, bool $verified = false): User
    {
        return User::query()->forceCreate([
            'id' => 'h'.Str::random(8),
            'name' => $name,
            'email' => $email,
            'password' => $password,
            'type' => 'human',
            'email_verified_at' => $verified ? now() : null,
        ]);
    }

    /** Generate the avatar and dispatch the verification event after the account commits. */
    public function registered(User $user): void
    {
        $this->avatars->generate($user);
        event(new Registered($user));
    }

    /** Apply a partial profile update and return whether the email address changed. */
    /** @param array{name?: string, email?: string} $attributes */
    public function updateProfile(User $user, array $attributes): bool
    {
        $user->fill($attributes);
        $emailChanged = $user->isDirty('email');
        $nameChanged = $user->isDirty('name');

        if ($emailChanged) {
            $user->email_verified_at = null;
        }

        $user->save();

        if ($nameChanged) {
            $this->avatars->generate($user);
        }

        return $emailChanged;
    }

    /** Uses the model's hashing cast for both Breeze and v1 password changes. */
    public function changePassword(User $user, string $password): void
    {
        $user->update(['password' => $password]);
    }

    /** Verified accounts have no verification mail to send. */
    public function sendVerification(User $user): void
    {
        if (! $user->hasVerifiedEmail()) {
            $user->sendEmailVerificationNotification();
        }
    }
}
