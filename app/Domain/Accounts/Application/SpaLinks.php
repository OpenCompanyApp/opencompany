<?php

namespace App\Domain\Accounts\Application;

use App\Models\User;
use Illuminate\Support\Facades\URL;

/** Owns the configurable SPA mount for server-generated navigation. */
class SpaLinks
{
    public static function basePath(): string
    {
        $mount = trim((string) config('app.spa_base_path'), '/');

        // Existing installations can still have the former example's explicit
        // /next setting. That path now only provides compatibility redirects.
        return $mount === 'next' ? '/' : '/'.$mount;
    }

    /** Join a route relative to the configured SPA mount, including root at cutover. */
    public static function path(string $route = ''): string
    {
        return rtrim(self::basePath(), '/').'/'.ltrim($route, '/');
    }

    /**
     * Build a workspace link from raw path segments and optional query values.
     * Bot messages need an absolute URL, while redirects and Mini App panels
     * use relative paths on the current installation.
     *
     * @param  list<string>  $segments
     * @param  array<string, mixed>  $query
     */
    public static function workspace(string $slug, array $segments = [], array $query = [], bool $absolute = false): string
    {
        $path = self::path(implode('/', array_map(rawurlencode(...), ['w', $slug, ...$segments])));
        $search = http_build_query($query, encoding_type: PHP_QUERY_RFC3986);

        return ($absolute ? rtrim((string) config('app.url'), '/').$path : $path).($search === '' ? '' : '?'.$search);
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
