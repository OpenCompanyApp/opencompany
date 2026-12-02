<?php

use App\Http\Controllers\Api\V1\Work\ActivityController;
use App\Http\Controllers\Api\V1\Work\AgentRunController;
use App\Http\Controllers\Api\V1\Work\ApprovalController;
use App\Http\Controllers\Api\V1\Work\TaskController;
use App\Http\Controllers\Api\V1\Work\TaskStepController;
use App\Http\Controllers\Api\V1\Work\WorkParticipantController;
use App\Http\Controllers\Api\V1\Work\WorkReportController;
use Illuminate\Support\Facades\Route;

Route::get('tasks', [TaskController::class, 'index']);
Route::post('tasks', [TaskController::class, 'store']);
Route::get('tasks/counts', [TaskController::class, 'counts']);

Route::prefix('tasks/{task}')->where(['task' => '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}'])->group(function (): void {
    Route::get('/', [TaskController::class, 'show']);
    Route::patch('/', [TaskController::class, 'update']);
    Route::delete('/', [TaskController::class, 'destroy']);
    Route::get('subtasks', [TaskController::class, 'subtasks']);
    Route::post('transitions', [TaskController::class, 'transition']);
    Route::get('steps', [TaskStepController::class, 'index']);
    Route::post('steps', [TaskStepController::class, 'store']);

    Route::prefix('steps/{step}')->where(['step' => '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}'])->group(function (): void {
        Route::get('/', [TaskStepController::class, 'show']);
        Route::patch('/', [TaskStepController::class, 'update']);
        Route::post('complete', [TaskStepController::class, 'complete']);
    });
});

Route::get('approvals', [ApprovalController::class, 'index']);
Route::post('approvals', [ApprovalController::class, 'store']);
Route::get('approvals/counts', [ApprovalController::class, 'counts']);
Route::get('approvals/{approval}', [ApprovalController::class, 'show']);
Route::post('approvals/{approval}/decision', [ApprovalController::class, 'decide']);

Route::get('agent-runs', [AgentRunController::class, 'index']);
Route::get('agent-runs/{run}', [AgentRunController::class, 'show'])->whereUuid('run');
Route::post('agent-runs/{run}/revert', [AgentRunController::class, 'revert'])->whereUuid('run');

Route::get('activity', ActivityController::class);
Route::get('work-participants', WorkParticipantController::class);
Route::get('work-status', [WorkReportController::class, 'status']);
Route::get('token-usage', [WorkReportController::class, 'usage']);
