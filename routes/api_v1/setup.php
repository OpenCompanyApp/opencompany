<?php

use App\Http\Controllers\Api\V1\SetupController;
use App\Http\Middleware\RequireV1Session;
use Illuminate\Support\Facades\Route;

Route::get('setup', [SetupController::class, 'show']);
Route::post('setup', [SetupController::class, 'store'])->middleware(RequireV1Session::class);
