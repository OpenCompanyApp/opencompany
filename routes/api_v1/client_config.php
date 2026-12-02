<?php

use App\Http\Controllers\Api\V1\ClientConfigController;
use Illuminate\Support\Facades\Route;

Route::get('client-config', ClientConfigController::class);
