<?php

use App\Http\Api\V1\ApiErrors;
use App\Http\Middleware\EnsureWorkspaceAdmin;
use App\Http\Middleware\EnsureWorkspaceWriteAccess;
use App\Http\Middleware\HandleInertiaRequests;
use App\Http\Middleware\ResolveWorkspace;
use App\Http\Middleware\ValidateCsrfToken;
use Illuminate\Auth\Middleware\RedirectIfAuthenticated;
use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;
use Illuminate\Foundation\Configuration\Middleware;
use Illuminate\Http\Middleware\AddLinkHeadersForPreloadedAssets;
use Illuminate\Support\Facades\Route;

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        web: __DIR__.'/../routes/web.php',
        api: __DIR__.'/../routes/api.php',
        commands: __DIR__.'/../routes/console.php',
        channels: __DIR__.'/../routes/channels.php',
        health: '/up',
        then: static function (): void {
            Route::prefix('api/v1')->middleware(['api', 'throttle:api'])->group(base_path('routes/api_v1.php'));
        },
    )
    ->withMiddleware(function (Middleware $middleware): void {
        // Invariant: no hard-wired proxy list here. TrustProxies (global
        // middleware) falls back to config('trustedproxy.proxies') at request
        // time, which is env-driven via TRUSTED_PROXIES and defaults to
        // trusting no proxy. This callback runs before config is loaded, so
        // an env()/config() lookup here would be wrong under config:cache.
        // Never restore `trustProxies(at: '*')`: it lets any client spoof
        // X-Forwarded-For and dodge IP-keyed rate limits.

        $middleware->web(append: [
            HandleInertiaRequests::class,
            AddLinkHeadersForPreloadedAssets::class,
        ], replace: [
            Illuminate\Foundation\Http\Middleware\ValidateCsrfToken::class => ValidateCsrfToken::class,
        ]);

        $middleware->statefulApi();

        $middleware->alias([
            'resolve.workspace' => ResolveWorkspace::class,
            'workspace.admin' => EnsureWorkspaceAdmin::class,
            'workspace.writer' => EnsureWorkspaceWriteAccess::class,
        ]);

        RedirectIfAuthenticated::redirectUsing(fn () => route('home'));
    })
    ->withExceptions(function (Exceptions $exceptions): void {
        $exceptions->render(ApiErrors::render(...));
    })->create();
