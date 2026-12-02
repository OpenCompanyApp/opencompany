<?php

use App\Http\Middleware\ResolveV1Workspace;
use Illuminate\Support\Facades\Route;

// Area files register paths relative to /api/v1. Workspace areas enter with
// membership and read-only enforcement already applied.
foreach (glob(__DIR__.'/api_v1/*.php') ?: [] as $area) {
    require $area;
}

Route::prefix('workspaces/{workspace}')
    ->middleware(['auth:sanctum', ResolveV1Workspace::class, 'workspace.writer'])
    ->group(function (): void {
        foreach (glob(__DIR__.'/api_v1/workspace/*.php') ?: [] as $area) {
            require $area;
        }
    });
