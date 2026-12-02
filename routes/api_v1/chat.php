<?php

use App\Http\Controllers\Api\V1\Chat\AttachmentController;
use Illuminate\Support\Facades\Route;

// This one download accepts an exact signed URL without an authenticated
// session. AttachmentController applies the path scope for both auth modes.
Route::get('workspaces/{workspace}/channels/{channel}/attachments/{attachment}', [AttachmentController::class, 'download'])
    ->name('api.v1.chat.attachments.download');
