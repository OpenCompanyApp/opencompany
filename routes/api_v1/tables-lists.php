<?php

use App\Http\Controllers\Api\V1\TablesLists\TableTransferController;
use Illuminate\Support\Facades\Route;

// Signature redemption is session-independent. The issuing operation remains scoped and authenticated.
Route::get('workspaces/{workspace}/tables/{table}/export/signed', [TableTransferController::class, 'redeem'])
    ->whereUuid(['workspace', 'table'])
    ->middleware('signed')
    ->name('api.v1.table-export.signed');
