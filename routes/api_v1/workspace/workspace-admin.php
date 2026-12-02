<?php

use App\Domain\Settings\Application\SettingsCommands;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\DiskController;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\InvitationController;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\LedgerController;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\MemberController;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\PolicyGrantController;
use App\Http\Controllers\Api\V1\WorkspaceAdmin\SettingsController;
use Illuminate\Support\Facades\Route;

Route::get('/settings', [SettingsController::class, 'show']);
Route::patch('/settings', [SettingsController::class, 'update']);
Route::get('/settings/workspace', [SettingsController::class, 'profile']);
Route::patch('/settings/workspace', [SettingsController::class, 'updateProfile']);
Route::get('/settings/diagnostics', [SettingsController::class, 'diagnostics']);
Route::post('/settings/commands/{command}', [SettingsController::class, 'command'])
    ->whereIn('command', array_map(fn (string $command) => str_replace('_', '-', $command), SettingsCommands::names()));

Route::get('/members', [MemberController::class, 'index']);
Route::get('/members/{member}', [MemberController::class, 'show'])->whereUuid('member');
Route::patch('/members/{member}', [MemberController::class, 'update'])->whereUuid('member');
Route::delete('/members/{member}', [MemberController::class, 'destroy'])->whereUuid('member');

Route::get('/invitations', [InvitationController::class, 'index']);
Route::post('/invitations', [InvitationController::class, 'store']);
Route::delete('/invitations/{invitation}', [InvitationController::class, 'destroy'])->whereUuid('invitation');

Route::get('/authorization-ledger', [LedgerController::class, 'index']);
Route::get('/authorization-ledger/integrity', [LedgerController::class, 'verify']);

Route::prefix('/agents/{agent}/policy-grants')->group(function (): void {
    Route::get('/', [PolicyGrantController::class, 'index'])->whereUuid('agent');
    Route::post('/', [PolicyGrantController::class, 'store'])->whereUuid('agent');
    Route::get('/{grant}', [PolicyGrantController::class, 'show'])->whereUuid('grant')->whereUuid('agent');
    Route::delete('/{grant}', [PolicyGrantController::class, 'destroy'])->whereUuid('grant')->whereUuid('agent');
});

Route::get('/storage-disks', [DiskController::class, 'index']);
Route::post('/storage-disks', [DiskController::class, 'store']);
Route::prefix('/storage-disks/{disk}')->group(function (): void {
    Route::get('/', [DiskController::class, 'show'])->whereUuid('disk');
    Route::patch('/', [DiskController::class, 'update'])->whereUuid('disk');
    Route::delete('/', [DiskController::class, 'destroy'])->whereUuid('disk');
    Route::post('/test-connection', [DiskController::class, 'test'])->whereUuid('disk');
    Route::post('/make-default', [DiskController::class, 'setDefault'])->whereUuid('disk');
});
