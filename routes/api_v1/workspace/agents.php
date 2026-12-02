<?php

use App\Http\Controllers\Api\V1\Agents\AgentController;
use App\Http\Controllers\Api\V1\Agents\AgentGrantController;
use App\Http\Controllers\Api\V1\Agents\AgentIdentityController;
use App\Http\Controllers\Api\V1\People\PersonController;
use App\Http\Middleware\EnsureWorkspaceWriteAccess;
use Illuminate\Support\Facades\Route;

Route::get('/agent-models', [AgentController::class, 'models']);
Route::get('/agents', [AgentController::class, 'index']);
Route::post('/agents', [AgentController::class, 'store']);
Route::get('/agents/{agent}', [AgentController::class, 'show']);
Route::patch('/agents/{agent}', [AgentController::class, 'update']);
Route::delete('/agents/{agent}', [AgentController::class, 'destroy']);
Route::get('/agents/{agent}/overview', [AgentController::class, 'overview']);
Route::get('/agents/{agent}/identity-files', [AgentIdentityController::class, 'index']);
Route::put('/agents/{agent}/identity-files/{kind}', [AgentIdentityController::class, 'update'])
    ->whereIn('kind', ['identity', 'instructions', 'memory']);
Route::put('/agents/{agent}/grants/tools', [AgentGrantController::class, 'tools']);
Route::put('/agents/{agent}/grants/{scope}', [AgentGrantController::class, 'access'])
    ->whereIn('scope', ['channels', 'document-folders', 'file-folders', 'integrations']);

Route::get('/people', [PersonController::class, 'index']);
Route::group([EnsureWorkspaceWriteAccess::VIEWER_ALLOWED => true], function (): void {
    Route::put('/people/me/presence', [PersonController::class, 'presence']);
});
Route::get('/people/{person}', [PersonController::class, 'show']);
