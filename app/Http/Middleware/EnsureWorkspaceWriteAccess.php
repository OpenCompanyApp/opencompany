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
 * Every state-changing API request (anything but GET, HEAD, OPTIONS) in a
 * workspace needs `workspace.write`, decided by AuthorizationService; a
 * viewer gets a 403 `role_read_only` before any controller runs. Endpoint
 * rules (channel membership, document sharing, agent management) still apply
 * on top: this guard only removes writes for read-only roles, it never
 * grants anything.
 *
 * Runs after ResolveV1Workspace. Per-user writes may explicitly bypass this
 * guard on the route and still enforce their own caller-specific policies.
 */
class EnsureWorkspaceWriteAccess
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    public function handle(Request $request, Closure $next): Response
    {
        $user = $request->user();
        $workspace = app()->bound('currentWorkspace') ? app('currentWorkspace') : null;

        if ($request->isMethodSafe() || $user === null || $user->isAgent() || ! $workspace instanceof Workspace) {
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
