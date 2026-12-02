<?php

use App\Http\Controllers\Api\V1\InvitationController;
use App\Http\Middleware\RequireV1Session;
use Illuminate\Support\Facades\Route;

Route::get('invitations/{token}', [InvitationController::class, 'show']);
Route::post('invitations/{token}/accept', [InvitationController::class, 'accept'])->middleware(RequireV1Session::class);
