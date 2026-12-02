<?php

use App\Http\Controllers\Api\V1\WorkspaceController;
use App\Http\Middleware\RequireV1VerifiedEmail;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->group(function (): void {
    Route::get('workspaces', [WorkspaceController::class, 'index']);
    Route::post('workspaces', [WorkspaceController::class, 'store'])->middleware(RequireV1VerifiedEmail::class);
});
