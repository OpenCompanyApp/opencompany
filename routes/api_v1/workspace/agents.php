<?php

use App\Http\Controllers\Api\V1\Agents\AgentController;
use Illuminate\Support\Facades\Route;

Route::get('/agents', [AgentController::class, 'index']);
