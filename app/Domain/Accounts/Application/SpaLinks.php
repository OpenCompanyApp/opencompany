<?php

namespace App\Domain\Accounts\Application;

use App\Models\User;
use Illuminate\Support\Facades\URL;

/** Generates public links for notifications and the signed verification handoff. */
class SpaLinks
{
    public static function basePath(): string
    {
        return '/'.trim((string) config('app.spa_base_path'), '/');
    }

    /** Join a route relative to the configured SPA mount, including root at cutover. */
    public static function path(string $route = ''): string
    {
        return rtrim(self::basePath(), '/').'/'.ltrim($route, '/');
    }

    public static function passwordReset(User $user, string $token): string
    {
        return url(self::path('reset-password/'.rawurlencode($token))).'?'.http_build_query(
            ['email' => $user->getEmailForPasswordReset()], encoding_type: PHP_QUERY_RFC3986,
        );
    }

    public static function emailVerification(User $user): string
    {
        return URL::temporarySignedRoute('spa.verification.verify', now()->addMinutes(config('auth.verification.expire', 60)), [
            'id' => $user->getKey(),
            'hash' => sha1($user->getEmailForVerification()),
        ]);
    }

    public static function invitation(string $token): string
    {
        return url(self::path('invite/'.rawurlencode($token)));
    }
}
