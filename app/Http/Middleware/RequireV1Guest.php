<?php

namespace App\Http\Middleware;

use App\Http\Api\V1\ApiProblem;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/** Prevents a guest endpoint from silently replacing an authenticated session. */
class RequireV1Guest
{
    public function handle(Request $request, Closure $next): Response
    {
        if ($request->user('sanctum') !== null) {
            throw new ApiProblem(409, 'conflict', 'This operation requires a guest session.');
        }

        return $next($request);
    }
}
