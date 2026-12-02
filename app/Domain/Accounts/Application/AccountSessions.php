<?php

namespace App\Domain\Accounts\Application;

use App\Models\User;
use Illuminate\Auth\Events\Lockout;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\RateLimiter;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\TooManyRequestsHttpException;

/** Owns the password-based web session lifecycle shared by Breeze and the SPA API. */
class AccountSessions
{
    /** Attempt a login within the shared per-email/IP budget and rotate the session on success. */
    public function login(Request $request, string $email, string $password, bool $remember): User
    {
        $key = Str::transliterate(Str::lower($email).'|'.$request->ip());

        if (RateLimiter::tooManyAttempts($key, 5)) {
            event(new Lockout($request));
            $seconds = RateLimiter::availableIn($key);

            throw new TooManyRequestsHttpException($seconds, trans('auth.throttle', [
                'seconds' => $seconds,
                'minutes' => ceil($seconds / 60),
            ]));
        }

        if (! Auth::guard('web')->attempt(['email' => $email, 'password' => $password], $remember)) {
            RateLimiter::hit($key);

            throw InvalidCredentials::withMessages(['email' => trans('auth.failed')]);
        }

        RateLimiter::clear($key);
        $request->session()->regenerate();

        /** @var User $user */
        $user = Auth::guard('web')->user();

        return $user;
    }

    /** Start a session after the account transaction has committed. */
    public function start(Request $request, User $user): void
    {
        Auth::guard('web')->login($user);
        $request->session()->regenerate();
    }

    /** Drop the server-side session and rotate the cookie-backed CSRF token. */
    public function logout(Request $request): void
    {
        Auth::guard('web')->logout();
        $request->session()->invalidate();
        $request->session()->regenerateToken();
    }

    /** Record recent password confirmation for the current browser session. */
    public function confirm(Request $request, string $password): void
    {
        $user = $request->user();

        if (! Auth::guard('web')->validate(['email' => $user?->email, 'password' => $password])) {
            throw ValidationException::withMessages(['password' => __('auth.password')]);
        }

        $request->session()->passwordConfirmed();
    }
}
