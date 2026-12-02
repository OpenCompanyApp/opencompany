<?php

use App\Domain\Accounts\Application\SpaLinks;
use App\Http\Controllers\Api\CalendarFeedController;
use App\Http\Controllers\TelegramFileDownloadController;
use App\Http\Controllers\TelegramLinkController;
use App\Http\Controllers\VerifyEmailController;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Broadcast;
use Illuminate\Support\Facades\Route;

// Server entry points keep their own middleware and take precedence over the SPA.
Broadcast::routes(['middleware' => ['web', 'auth']]);
Route::get('/cal/{token}.ics', [CalendarFeedController::class, 'feed']);

// Telegram messages can outlive the version of the app that published them.
Route::get('/api/files/{file}/download', TelegramFileDownloadController::class)
    ->middleware(['auth', 'throttle:api'])
    ->name('telegram.file.download');

Route::get('/telegram/link/{token}', TelegramLinkController::class)
    ->middleware(['auth', 'signed', 'throttle:6,1'])
    ->name('telegram.link.claim');

Route::middleware(['auth', 'signed', 'throttle:6,1'])->group(function () {
    Route::get('/email/verify/{id}/{hash}', VerifyEmailController::class)->name('spa.verification.verify');
    // Already-issued links must keep their original path for signature validation.
    Route::get('/verify-email/{id}/{hash}', VerifyEmailController::class)->name('verification.verify');
});

// Telegram launch credentials belong to the separate Mini App entry.
$miniAppPath = SpaLinks::path('telegram/mini-app');
if ($miniAppPath !== '/telegram/mini-app') {
    Route::get('/telegram/mini-app', function (Request $request) use ($miniAppPath) {
        $query = $request->server('QUERY_STRING');

        return redirect($miniAppPath.($query ? '?'.$query : ''));
    })->name('telegram.mini-app');
}

Route::get($miniAppPath, function () {
    $entry = public_path(ltrim(SpaLinks::path('telegram.html'), '/'));
    abort_unless(is_file($entry), 404);

    return response()->file($entry, ['Cache-Control' => 'no-cache', 'Content-Type' => 'text/html; charset=utf-8']);
})->withoutMiddleware('web');

Route::get('/next/{path?}', function (Request $request) {
    // Preserve the wire path and query, including repeated parameters and
    // escaped slashes. Pin the origin even if the remaining path starts //.
    $target = substr($request->getRequestUri(), strlen('/next'));
    if (! str_starts_with($target, '/')) {
        $target = '/'.$target;
    }

    return redirect()->away($request->getSchemeAndHttpHost().$target, 301);
})->where('path', '.*')->withoutMiddleware('web');

Route::match(['GET', 'HEAD'], '{spaPath?}', function (Request $request) {
    // A missing API, webhook or static resource must retain its HTTP 404. Only
    // document navigations reach the client router, including its own 404 page.
    abort_if($request->is('api', 'api/*', 'ai-gateway', 'ai-gateway/*',
        'webhooks', 'webhooks/*', 'broadcasting', 'broadcasting/*', 'sanctum', 'sanctum/*',
        'storage', 'storage/*', 'app', 'app/*', 'app-assets', 'app-assets/*',
        'up', 'up/*', 'cal', 'cal/*', 'email/verify', 'email/verify/*',
        'telegram/link', 'telegram/link/*', 'internal/chatogrator', 'internal/chatogrator/*')
        || pathinfo($request->path(), PATHINFO_EXTENSION) !== '', 404);

    $entry = public_path(ltrim(SpaLinks::path('spa.html'), '/'));
    abort_unless(is_file($entry), 404);

    return response()->file($entry, ['Cache-Control' => 'no-cache', 'Content-Type' => 'text/html; charset=utf-8']);
})->where('spaPath', '.*')->fallback()->withoutMiddleware('web');
