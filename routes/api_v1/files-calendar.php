<?php

use App\Http\Controllers\Api\V1\FilesCalendar\FileController;
use Illuminate\Support\Facades\Route;

// The signed URL is redeemed without a session or bearer credential.
Route::get('file-downloads/{tenant}/{file}/{version}', [FileController::class, 'signedDownload'])
    ->middleware('signed')->name('api.v1.files.signed-download');
