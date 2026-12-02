<?php

use App\Http\Controllers\Api\V1\Account\NotificationController;
use App\Http\Controllers\Api\V1\Account\SearchController;
use Illuminate\Support\Facades\Route;

Route::get('notifications', [NotificationController::class, 'index']);
Route::get('notifications/unread-count', [NotificationController::class, 'count']);
Route::post('notifications/mark-all-read', [NotificationController::class, 'markAllRead']);
Route::patch('notifications/{notification}', [NotificationController::class, 'update']);

Route::get('search', SearchController::class);
