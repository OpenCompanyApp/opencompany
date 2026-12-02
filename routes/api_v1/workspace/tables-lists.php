<?php

use App\Http\Controllers\Api\V1\TablesLists\ListCommentController;
use App\Http\Controllers\Api\V1\TablesLists\ListItemController;
use App\Http\Controllers\Api\V1\TablesLists\ListReferenceController;
use App\Http\Controllers\Api\V1\TablesLists\ListStatusController;
use App\Http\Controllers\Api\V1\TablesLists\ListTemplateController;
use App\Http\Controllers\Api\V1\TablesLists\TableColumnController;
use App\Http\Controllers\Api\V1\TablesLists\TableController;
use App\Http\Controllers\Api\V1\TablesLists\TableRowController;
use App\Http\Controllers\Api\V1\TablesLists\TableTransferController;
use App\Http\Controllers\Api\V1\TablesLists\TableViewController;
use Illuminate\Support\Facades\Route;

Route::prefix('tables')->group(function (): void {
    Route::get('/', [TableController::class, 'index']);
    Route::post('/', [TableController::class, 'store']);
    Route::get('trash', [TableController::class, 'trash']);
    Route::get('stats', [TableController::class, 'stats']);

    Route::prefix('{table}')->where(['table' => '[0-9a-fA-F-]{36}'])->group(function (): void {
        Route::get('/', [TableController::class, 'show']);
        Route::patch('/', [TableController::class, 'update']);
        Route::delete('/', [TableController::class, 'destroy']);
        Route::post('restore', [TableController::class, 'restore']);
        Route::delete('purge', [TableController::class, 'purge']);
        Route::post('duplicate', [TableController::class, 'duplicate']);
        Route::get('export', [TableTransferController::class, 'download']);
        Route::post('export/download-url', [TableTransferController::class, 'downloadUrl'])->withoutMiddleware('workspace.writer');
        Route::post('import', [TableTransferController::class, 'import']);

        Route::get('columns', [TableColumnController::class, 'index']);
        Route::post('columns', [TableColumnController::class, 'store']);
        Route::put('columns/order', [TableColumnController::class, 'reorder'])->name('api.v1.tables.columns.reorder');
        Route::get('columns/{column}', [TableColumnController::class, 'show'])->whereUuid('column');
        Route::patch('columns/{column}', [TableColumnController::class, 'update'])->whereUuid('column');
        Route::delete('columns/{column}', [TableColumnController::class, 'destroy'])->whereUuid('column');

        Route::get('rows', [TableRowController::class, 'index']);
        Route::post('rows', [TableRowController::class, 'store']);
        Route::post('rows/bulk-create', [TableRowController::class, 'bulkCreate'])->name('api.v1.tables.rows.bulk-create');
        Route::post('rows/bulk-trash', [TableRowController::class, 'bulkDelete']);
        Route::get('rows/{row}', [TableRowController::class, 'show'])->whereUuid('row');
        Route::patch('rows/{row}', [TableRowController::class, 'update'])->whereUuid('row');
        Route::delete('rows/{row}', [TableRowController::class, 'destroy'])->whereUuid('row');
        Route::post('rows/{row}/restore', [TableRowController::class, 'restore'])->whereUuid('row');

        Route::get('views', [TableViewController::class, 'index']);
        Route::post('views', [TableViewController::class, 'store']);
        Route::get('views/{view}', [TableViewController::class, 'show'])->whereUuid('view');
        Route::patch('views/{view}', [TableViewController::class, 'update'])->whereUuid('view');
        Route::delete('views/{view}', [TableViewController::class, 'destroy'])->whereUuid('view');
    });
});

Route::get('list-assignees', [ListReferenceController::class, 'assignees']);
Route::get('list-channels', [ListReferenceController::class, 'channels']);

Route::prefix('list-items')->group(function (): void {
    Route::get('/', [ListItemController::class, 'index']);
    Route::post('/', [ListItemController::class, 'store']);
    Route::put('order', [ListItemController::class, 'reorder'])->name('api.v1.list-items.reorder');
    Route::get('{item}', [ListItemController::class, 'show']);
    Route::patch('{item}', [ListItemController::class, 'update']);
    Route::delete('{item}', [ListItemController::class, 'destroy']);
    Route::post('{item}/restore', [ListItemController::class, 'restore']);

    Route::get('{item}/comments', [ListCommentController::class, 'index']);
    Route::post('{item}/comments', [ListCommentController::class, 'store']);
    Route::get('{item}/comments/{comment}', [ListCommentController::class, 'show']);
    Route::delete('{item}/comments/{comment}', [ListCommentController::class, 'destroy']);
});

Route::prefix('list-statuses')->group(function (): void {
    Route::get('/', [ListStatusController::class, 'index']);
    Route::post('/', [ListStatusController::class, 'store']);
    Route::put('order', [ListStatusController::class, 'reorder']);
    Route::get('{status}', [ListStatusController::class, 'show']);
    Route::patch('{status}', [ListStatusController::class, 'update']);
    Route::delete('{status}', [ListStatusController::class, 'destroy']);
});

Route::prefix('list-templates')->group(function (): void {
    Route::get('/', [ListTemplateController::class, 'index']);
    Route::post('/', [ListTemplateController::class, 'store']);
    Route::get('{template}', [ListTemplateController::class, 'show']);
    Route::patch('{template}', [ListTemplateController::class, 'update']);
    Route::delete('{template}', [ListTemplateController::class, 'destroy']);
    Route::post('{template}/items', [ListTemplateController::class, 'instantiate'])->name('api.v1.list-templates.items.store');
});
