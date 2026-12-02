<?php

namespace App\Http\Middleware;

use App\Http\Api\V1\ApiProblem;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/** Gives email verification failures a redirect-free, stable API response. */
class RequireV1VerifiedEmail
{
    public function handle(Request $request, Closure $next): Response
    {
        if (! $request->user()?->hasVerifiedEmail()) {
            throw new ApiProblem(403, 'email_verification_required', 'Your email address is not verified.');
        }

        return $next($request);
    }
}
