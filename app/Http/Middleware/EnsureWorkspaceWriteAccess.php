<?php

namespace App\Http\Middleware;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Workspace;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/**
 * Read-only enforcement for the `viewer` role (GIN-1197 fixed roles).
 *
 * Unsafe workspace requests require `workspace.write` unless the route opts
 * in for caller-owned read state or presence. ResolveV1Workspace checks
 * membership first. Resource policies still run for exempt operations.
 */
class EnsureWorkspaceWriteAccess
{
    /** Route action attribute for operations that only update the caller's state. */
    public const VIEWER_ALLOWED = 'viewer_allowed';

    public function __construct(private readonly AuthorizationService $authorization) {}

    public function handle(Request $request, Closure $next): Response
    {
        $user = $request->user();
        $workspace = app()->bound('currentWorkspace') ? app('currentWorkspace') : null;

        if ($request->isMethodSafe() || $user === null || $user->isAgent() || ! $workspace instanceof Workspace
            || $request->route()?->getAction(self::VIEWER_ALLOWED) === true) {
            return $next($request);
        }

        $decision = $this->authorization->decide($user, 'workspace.write', $workspace, [
            'method' => $request->method(),
            'route' => (string) $request->route()?->uri(),
        ]);
        if (! $decision->allowed()) {
            throw new AuthorizationDenied('workspace.write', $decision);
        }

        return $next($request);
    }
}
