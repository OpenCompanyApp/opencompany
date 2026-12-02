<?php

use App\Http\Controllers\Api\V1\FilesCalendar\FileController;
use App\Http\Controllers\Api\V1\FilesCalendar\CalendarAttendeeController;
use App\Http\Controllers\Api\V1\FilesCalendar\CalendarEventController;
use App\Http\Controllers\Api\V1\FilesCalendar\CalendarFeedController;
use App\Http\Controllers\Api\V1\FilesCalendar\CalendarTransferController;
use App\Http\Controllers\Api\V1\FilesCalendar\StorageDiskController;
use Illuminate\Support\Facades\Route;

Route::get('files', [FileController::class, 'index']);
Route::get('files/trash', [FileController::class, 'trash']);
Route::post('files', [FileController::class, 'store']);
Route::post('folders', [FileController::class, 'createFolder']);
Route::get('files/{file}', [FileController::class, 'show']);
Route::patch('files/{file}', [FileController::class, 'update']);
Route::delete('files/{file}', [FileController::class, 'destroy']);
Route::post('files/{file}/restore', [FileController::class, 'restore']);
Route::delete('files/{file}/purge', [FileController::class, 'purge']);
Route::post('files/{file}/copy', [FileController::class, 'copy']);
Route::get('files/{file}/download', [FileController::class, 'download'])->name('api.v1.files.download');
Route::post('files/{file}/download-url', [FileController::class, 'downloadUrl'])->withoutMiddleware('workspace.writer');

Route::get('calendar/events', [CalendarEventController::class, 'index']);
Route::post('calendar/events', [CalendarEventController::class, 'store']);
Route::get('calendar/events/{event}', [CalendarEventController::class, 'show']);
Route::patch('calendar/events/{event}', [CalendarEventController::class, 'update']);
Route::delete('calendar/events/{event}', [CalendarEventController::class, 'destroy']);

Route::get('calendar/feeds', [CalendarFeedController::class, 'index']);
Route::post('calendar/feeds', [CalendarFeedController::class, 'store']);
Route::get('calendar/feeds/{feed}', [CalendarFeedController::class, 'show']);
Route::patch('calendar/feeds/{feed}', [CalendarFeedController::class, 'update']);
Route::delete('calendar/feeds/{feed}', [CalendarFeedController::class, 'destroy']);

Route::get('calendar/events/{event}/attendees', [CalendarAttendeeController::class, 'index']);
Route::post('calendar/events/{event}/attendees', [CalendarAttendeeController::class, 'store']);
Route::get('calendar/events/{event}/attendees/{attendee}', [CalendarAttendeeController::class, 'show']);
Route::patch('calendar/events/{event}/attendees/{attendee}', [CalendarAttendeeController::class, 'update']);
Route::delete('calendar/events/{event}/attendees/{attendee}', [CalendarAttendeeController::class, 'destroy']);

Route::get('calendar/export', [CalendarTransferController::class, 'export']);
Route::post('calendar/import-file', [CalendarTransferController::class, 'importFile']);
Route::post('calendar/import-url', [CalendarTransferController::class, 'importUrl']);

Route::get('storage-disks', [StorageDiskController::class, 'index']);
Route::post('storage-disks', [StorageDiskController::class, 'store']);
Route::get('storage-disks/{disk}', [StorageDiskController::class, 'show']);
Route::patch('storage-disks/{disk}', [StorageDiskController::class, 'update']);
Route::delete('storage-disks/{disk}', [StorageDiskController::class, 'destroy']);
Route::post('storage-disks/{disk}/make-default', [StorageDiskController::class, 'makeDefault']);
Route::post('storage-disks/{disk}/test-connection', [StorageDiskController::class, 'testConnection']);
