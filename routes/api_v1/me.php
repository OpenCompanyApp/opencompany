<?php

use App\Http\Controllers\Api\V1\MeController;
use App\Http\Middleware\RequireV1Session;
use Illuminate\Support\Facades\Route;

Route::middleware('auth:sanctum')->group(function (): void {
    Route::get('me', [MeController::class, 'show']);
    Route::patch('me', [MeController::class, 'update']);
    Route::put('me/password', [MeController::class, 'changePassword']);
    Route::delete('me', [MeController::class, 'destroy'])->middleware(RequireV1Session::class);
});
