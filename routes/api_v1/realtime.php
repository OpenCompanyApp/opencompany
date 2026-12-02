<?php

use App\Http\Controllers\Api\V1\RealtimeAuthController;
use Illuminate\Support\Facades\Route;

Route::post('realtime/auth', RealtimeAuthController::class)
    ->middleware('auth:sanctum')
    ->name('api.v1.realtime.auth');
