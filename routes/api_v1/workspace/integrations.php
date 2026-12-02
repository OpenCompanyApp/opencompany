<?php

use App\Http\Controllers\Api\V1\Integrations\CodexConnectionController;
use App\Http\Controllers\Api\V1\Integrations\GatewayController;
use App\Http\Controllers\Api\V1\Integrations\McpServerController;
use App\Http\Controllers\Api\V1\Integrations\MemoryController;
use App\Http\Controllers\Api\V1\Integrations\ProviderAccountController;
use App\Http\Controllers\Api\V1\Integrations\ProviderController;
use App\Http\Controllers\Api\V1\Integrations\TelegramController;
use Illuminate\Support\Facades\Route;

Route::prefix('ai-gateway')->group(function (): void {
    Route::get('settings', [GatewayController::class, 'settings']);
    Route::put('settings', [GatewayController::class, 'updateSettings']);
    Route::get('keys', [GatewayController::class, 'index']);
    Route::post('keys', [GatewayController::class, 'store']);
    Route::delete('keys/{key}', [GatewayController::class, 'destroy']);
});

Route::prefix('mcp-servers')->group(function (): void {
    Route::get('/', [McpServerController::class, 'index']);
    Route::post('/', [McpServerController::class, 'store']);
    Route::post('connection-check', [McpServerController::class, 'checkDraft']);
    Route::get('{server}', [McpServerController::class, 'show']);
    Route::patch('{server}', [McpServerController::class, 'update']);
    Route::delete('{server}', [McpServerController::class, 'destroy']);
    Route::post('{server}/connection-check', [McpServerController::class, 'check']);
    Route::post('{server}/tool-discovery', [McpServerController::class, 'discover']);
});

foreach (['ai-providers' => 'ai-models', 'web-providers' => 'web-providers', 'chat-providers' => 'chat-platforms'] as $collection => $category) {
    Route::get($collection, [ProviderController::class, 'index'])->defaults('provider_category', $category);
    Route::get($collection.'/{provider}', [ProviderController::class, 'show'])->defaults('provider_category', $category);
    Route::patch($collection.'/{provider}', [ProviderController::class, 'update'])->defaults('provider_category', $category);
    Route::post($collection.'/{provider}/connection-check', [ProviderController::class, 'check'])->defaults('provider_category', $category);
    Route::get($collection.'/{provider}/accounts', [ProviderAccountController::class, 'index'])->defaults('provider_category', $category);
    Route::post($collection.'/{provider}/accounts', [ProviderAccountController::class, 'store'])->defaults('provider_category', $category);
    Route::delete($collection.'/{provider}/accounts/{alias}', [ProviderAccountController::class, 'destroy'])->where('alias', '[a-z0-9_]{1,32}')->defaults('provider_category', $category);
    Route::put($collection.'/{provider}/accounts/{alias}/default', [ProviderAccountController::class, 'setDefault'])->where('alias', '[a-z0-9_]{1,32}')->defaults('provider_category', $category);
}

Route::post('ai-providers/{provider}/model-discovery', [ProviderController::class, 'refresh']);

Route::get('memory/settings', [MemoryController::class, 'show']);
Route::patch('memory/settings', [MemoryController::class, 'update']);
Route::get('memory/summary-model-providers', [MemoryController::class, 'summaryProviders']);
Route::get('embedding-models', [MemoryController::class, 'embeddingModels']);
Route::get('reranking-models', [MemoryController::class, 'rerankingModels']);
Route::get('ollama/status', [MemoryController::class, 'ollamaStatus']);
Route::post('ollama/model-pulls', [MemoryController::class, 'pull']);

Route::prefix('installation/codex')->group(function (): void {
    Route::get('connection', [CodexConnectionController::class, 'show']);
    Route::delete('connection', [CodexConnectionController::class, 'destroy']);
    Route::post('connection-check', [CodexConnectionController::class, 'check']);
    Route::post('device-attempts', [CodexConnectionController::class, 'start']);
    Route::post('device-attempts/{attempt}/poll', [CodexConnectionController::class, 'poll']);
});

Route::prefix('telegram')->group(function (): void {
    Route::get('diagnostics', [TelegramController::class, 'diagnostics']);
    Route::post('health-check', [TelegramController::class, 'health']);
    Route::post('profile-sync', [TelegramController::class, 'sync']);
    Route::put('webhook', [TelegramController::class, 'registerWebhook']);
    Route::post('webhook/secret-rotation', [TelegramController::class, 'rotateWebhookSecret']);
    Route::post('test-deliveries', [TelegramController::class, 'testDelivery']);
    Route::post('repairs', [TelegramController::class, 'repair']);
    Route::get('receipts', [TelegramController::class, 'receipts']);
    Route::post('receipts/{receipt}/replay', [TelegramController::class, 'replay']);
    Route::get('deliveries', [TelegramController::class, 'deliveries']);
    Route::post('deliveries/{delivery}/retry', [TelegramController::class, 'retry']);
});
