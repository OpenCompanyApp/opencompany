<?php

namespace App\Http\Middleware;

use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/** Gates browser session mutations on Sanctum having installed session and CSRF middleware. */
class RequireV1Session
{
    public function handle(Request $request, Closure $next): Response
    {
        abort_unless($request->hasSession(), 419, 'A first-party session with a CSRF token is required.');

        return $next($request);
    }
}
