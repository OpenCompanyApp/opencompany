<?php

use App\Http\Controllers\Api\AiGateway\ChatCompletionsController;
use App\Http\Controllers\Api\AiGateway\EmbeddingsController;
use App\Http\Controllers\Api\AiGateway\ModelsController;
use App\Http\Controllers\Api\ChatWebhookController;
use App\Http\Controllers\Api\TelegramWebhookController;
use App\Http\Middleware\AuthenticateAiGateway;
use Illuminate\Support\Facades\Route;

// Rate limiting invariant: every route in this file sits behind a named
// limiter (`throttle:<name>`) registered in AppServiceProvider with budgets
// from config/rate_limits.php. New routes must join one of the throttled
// groups below; never add inline numeric `throttle:N,M` here.

// ─── Webhooks (external, no auth, no workspace) ───────────────────
// Chat webhooks are keyed per IP + adapter and kept generous for Telegram bursts.
Route::middleware('throttle:chat-webhooks')->group(function () {
    Route::post('/webhooks/chat/{adapter}', ChatWebhookController::class);
    Route::post('/webhooks/telegram', [TelegramWebhookController::class, 'handle']); // Retired legacy endpoint; use /webhooks/chat/telegram
});

// OpenCompany AI Gateway (external, workspace resolved from bearer API key).
// Laravel's middleware priority may run the throttle before
// AuthenticateAiGateway whatever order is listed here, so the limiter resolves
// the key itself. The middleware separately enforces a per-IP auth-failure budget.
Route::prefix('/ai-gateway/v1')->middleware([AuthenticateAiGateway::class, 'throttle:ai-gateway'])->group(function () {
    Route::get('/models', ModelsController::class);
    Route::post('/chat/completions', ChatCompletionsController::class);
    Route::post('/embeddings', EmbeddingsController::class);
});
