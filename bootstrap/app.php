<?php

use App\Domain\Accounts\Application\SpaLinks;
use App\Http\Api\V1\ApiErrors;
use App\Http\Middleware\EnsureWorkspaceAdmin;
use App\Http\Middleware\EnsureWorkspaceWriteAccess;
use App\Http\Middleware\ResolveWorkspace;
use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;
use Illuminate\Foundation\Configuration\Middleware;
use Illuminate\Http\Request;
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

        $middleware->statefulApi();

        $middleware->alias([
            'resolve.workspace' => ResolveWorkspace::class,
            'workspace.admin' => EnsureWorkspaceAdmin::class,
            'workspace.writer' => EnsureWorkspaceWriteAccess::class,
        ]);

        $middleware->redirectGuestsTo(static function (Request $request): string {
            // SPA sign-in resumes only these signed server handoffs. Their raw
            // query strings are part of the signature and must survive login.
            $login = SpaLinks::path('login');

            return $request->routeIs('telegram.link.claim', 'spa.verification.verify', 'verification.verify')
                ? $login.'?redirect='.rawurlencode($request->getRequestUri())
                : $login;
        });
    })
    ->withExceptions(function (Exceptions $exceptions): void {
        $exceptions->render(ApiErrors::render(...));
    })->create();
