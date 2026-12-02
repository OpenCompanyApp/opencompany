<?php

use App\Http\Controllers\Api\V1\Chat\AttachmentController;
use App\Http\Controllers\Api\V1\Chat\ChannelController;
use App\Http\Controllers\Api\V1\Chat\MessageController;
use App\Http\Controllers\Api\V1\Chat\RuntimeController;
use App\Http\Middleware\EnsureWorkspaceWriteAccess;
use Illuminate\Support\Facades\Route;

Route::get('chat-status', [RuntimeController::class, 'status']);
Route::get('chat-participants', [ChannelController::class, 'participants']);
Route::put('direct-messages/{participant}', [ChannelController::class, 'openDirect']);
Route::get('channels', [ChannelController::class, 'index']);
Route::post('channels', [ChannelController::class, 'store']);
Route::prefix('channels/{channel}')->group(function (): void {
    Route::get('/', [ChannelController::class, 'show']);
    Route::put('members/{participant}', [ChannelController::class, 'addMember']);
    Route::delete('members/{participant}', [ChannelController::class, 'removeMember']);
    Route::group([EnsureWorkspaceWriteAccess::VIEWER_ALLOWED => true], function (): void {
        Route::put('read', [ChannelController::class, 'markRead']);
        Route::put('typing', [ChannelController::class, 'typing']);
    });
    Route::post('compact', [MessageController::class, 'compact']);

    Route::get('approval-cards', [RuntimeController::class, 'approvals']);
    Route::get('response-tasks', [RuntimeController::class, 'index']);
    Route::post('response-tasks/{task}/cancel', [RuntimeController::class, 'cancel']);

    Route::get('messages', [MessageController::class, 'index']);
    Route::post('messages', [MessageController::class, 'store']);
    Route::prefix('messages/{message}')->group(function (): void {
        Route::get('/', [MessageController::class, 'show']);
        Route::delete('/', [MessageController::class, 'destroy']);
        Route::post('reactions', [MessageController::class, 'addReaction']);
        Route::delete('reactions/{reaction}', [MessageController::class, 'removeReaction']);
        Route::put('pin', [MessageController::class, 'pin']);
        Route::delete('pin', [MessageController::class, 'unpin']);
    });

    Route::post('attachments', [AttachmentController::class, 'store']);
    Route::post('attachments/{attachment}/download-url', [AttachmentController::class, 'link'])->withoutMiddleware('workspace.writer');
});
