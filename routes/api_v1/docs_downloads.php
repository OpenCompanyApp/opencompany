<?php

use App\Http\Controllers\Api\V1\Docs\DocumentAttachmentController;
use Illuminate\Support\Facades\Route;

// The signed capability authorizes one download without a session cookie.
Route::get('/document-attachment-downloads/{workspace}/{document}/{attachment}', [DocumentAttachmentController::class, 'redeem'])
    ->middleware('signed')->name('api.v1.docs.attachments.redeem');
