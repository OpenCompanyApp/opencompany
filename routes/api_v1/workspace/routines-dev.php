<?php

use App\Http\Controllers\Api\V1\RoutinesDev\DeveloperController;
use App\Http\Controllers\Api\V1\RoutinesDev\RoutineController;
use Illuminate\Support\Facades\Route;

Route::get('routines', [RoutineController::class, 'index']);
Route::get('routines/trash', [RoutineController::class, 'trash']);
Route::post('routines', [RoutineController::class, 'store']);
Route::get('routine-schedule-preview', [RoutineController::class, 'previewSchedule']);
Route::post('routine-deletions', [RoutineController::class, 'bulkDelete']);
Route::post('routine-runs', [RoutineController::class, 'bulkRun']);

Route::prefix('routines/{routine}')->group(function (): void {
    Route::get('', [RoutineController::class, 'show']);
    Route::patch('', [RoutineController::class, 'update']);
    Route::delete('', [RoutineController::class, 'destroy']);
    Route::post('restore', [RoutineController::class, 'restore']);
    Route::delete('purge', [RoutineController::class, 'purge']);
    Route::get('runs', [RoutineController::class, 'runs']);
    Route::post('runs', [RoutineController::class, 'run']);
    Route::get('script-revisions', [RoutineController::class, 'revisions']);
    Route::get('script-revisions/{revision}', [RoutineController::class, 'revision'])->whereUuid('revision');
});

Route::get('developer/tool-catalog', [DeveloperController::class, 'catalog']);
Route::post('developer/code-executions', [DeveloperController::class, 'execute']);
