<?php

namespace App\Http\Middleware;

use App\Models\Workspace;
use Closure;
use Illuminate\Http\Request;
use Illuminate\Support\Str;
use Symfony\Component\HttpFoundation\Response;

/** Binds the path tenant through membership and scopes the binding to the request. */
class ResolveV1Workspace
{
    public function handle(Request $request, Closure $next): Response
    {
        $id = $request->route('workspace');
        $actor = $request->user();

        // Query through the membership before binding a tenant or fetching area objects.
        // Validate the UUID before querying PostgreSQL's native uuid column.
        abort_unless(is_string($id) && Str::isUuid($id) && $actor?->isHuman(), 404);

        $workspace = $actor->workspaces()->where('workspaces.id', $id)->firstOrFail();
        $previous = app()->bound('currentWorkspace') ? app('currentWorkspace') : null;
        app()->instance('currentWorkspace', $workspace);

        try {
            return $next($request);
        } finally {
            app()->forgetInstance('currentWorkspace');
            if ($previous instanceof Workspace) {
                app()->instance('currentWorkspace', $previous);
            }
        }
    }
}
