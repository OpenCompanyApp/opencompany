<?php

use App\Http\Controllers\Api\V1\Docs\DocumentAttachmentController;
use App\Http\Controllers\Api\V1\Docs\DocumentCommentController;
use App\Http\Controllers\Api\V1\Docs\DocumentController;
use App\Http\Controllers\Api\V1\Docs\DocumentVersionController;
use Illuminate\Support\Facades\Route;

Route::prefix('documents')->group(function (): void {
    Route::get('/', [DocumentController::class, 'index']);
    Route::post('/', [DocumentController::class, 'store']);
    Route::get('/search', [DocumentController::class, 'search']);

    Route::prefix('{document}')->group(function (): void {
        Route::get('/', [DocumentController::class, 'show']);
        Route::patch('/', [DocumentController::class, 'update']);
        Route::delete('/', [DocumentController::class, 'destroy']);
        Route::post('/restore', [DocumentController::class, 'restore']);

        Route::get('/comments', [DocumentCommentController::class, 'index']);
        Route::post('/comments', [DocumentCommentController::class, 'store']);
        Route::get('/comments/{comment}', [DocumentCommentController::class, 'show']);
        Route::patch('/comments/{comment}', [DocumentCommentController::class, 'update']);
        Route::delete('/comments/{comment}', [DocumentCommentController::class, 'destroy']);

        Route::get('/versions', [DocumentVersionController::class, 'index']);
        Route::get('/versions/{version}', [DocumentVersionController::class, 'show']);
        Route::post('/versions/{version}/restore', [DocumentVersionController::class, 'restore']);

        Route::get('/attachments', [DocumentAttachmentController::class, 'index']);
        Route::post('/attachments', [DocumentAttachmentController::class, 'store']);
        Route::get('/attachments/{attachment}', [DocumentAttachmentController::class, 'show']);
        Route::delete('/attachments/{attachment}', [DocumentAttachmentController::class, 'destroy']);
        Route::get('/attachments/{attachment}/download', [DocumentAttachmentController::class, 'download'])
            ->name('api.v1.docs.attachments.download');
        Route::post('/attachments/{attachment}/download-url', [DocumentAttachmentController::class, 'grant'])->withoutMiddleware('workspace.writer');
    });
});
