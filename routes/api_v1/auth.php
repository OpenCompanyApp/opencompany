<?php

use App\Http\Controllers\Api\V1\AuthController;
use App\Http\Middleware\RequireV1Guest;
use App\Http\Middleware\RequireV1Session;
use Illuminate\Cookie\Middleware\AddQueuedCookiesToResponse;
use Illuminate\Cookie\Middleware\EncryptCookies;
use Illuminate\Foundation\Http\Middleware\ValidateCsrfToken;
use Illuminate\Session\Middleware\StartSession;
use Illuminate\Support\Facades\Route;
use Laravel\Sanctum\Http\Middleware\EnsureFrontendRequestsAreStateful;

Route::prefix('auth')->group(function (): void {
    // Bootstrap the cookie even when a browser suppresses Referer on this
    // safe GET. Exclude Sanctum's middleware to avoid starting two sessions.
    Route::get('csrf', [AuthController::class, 'csrf'])
        ->withoutMiddleware(EnsureFrontendRequestsAreStateful::class)
        ->middleware([EncryptCookies::class, AddQueuedCookiesToResponse::class, StartSession::class, ValidateCsrfToken::class]);

    Route::middleware([RequireV1Session::class, RequireV1Guest::class])->group(function (): void {
        Route::post('login', [AuthController::class, 'login']);
        Route::post('register', [AuthController::class, 'register']);
        Route::post('password/forgot', [AuthController::class, 'forgotPassword']);
        Route::post('password/reset', [AuthController::class, 'resetPassword']);
    });

    Route::middleware(['auth:sanctum', RequireV1Session::class])->group(function (): void {
        Route::post('logout', [AuthController::class, 'logout']);
        Route::post('password/confirm', [AuthController::class, 'confirmPassword']);
        Route::post('email/verification-notification', [AuthController::class, 'sendVerification'])
            ->middleware('throttle:verification-mail');
    });
});
