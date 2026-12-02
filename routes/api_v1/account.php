<?php

use App\Domain\Chat\Telegram\Application\TelegramMiniApp;
use App\Http\Controllers\Api\V1\Account\TelegramMiniAppController;
use Illuminate\Support\Facades\Route;
use Laravel\Sanctum\Http\Middleware\EnsureFrontendRequestsAreStateful;

// The launch signature is the sole credential. In particular, a same-origin
// WebView must never inherit the browser session or need a CSRF cookie.
Route::prefix('telegram/mini-app')
    ->withoutMiddleware([EnsureFrontendRequestsAreStateful::class, 'throttle:api'])
    ->middleware('throttle:telegram-mini-app')
    ->group(function (): void {
        Route::post('workspaces', [TelegramMiniAppController::class, 'workspaces']);
        Route::post('workspaces/{workspace}/context', [TelegramMiniAppController::class, 'context']);
        Route::post('workspaces/{workspace}/panels/{panel}', [TelegramMiniAppController::class, 'panel'])
            ->whereIn('panel', TelegramMiniApp::PANELS);
        Route::post('workspaces/{workspace}/commands', [TelegramMiniAppController::class, 'command']);
    });
