<?php

use App\Jobs\RefreshMcpToolsJob;
use Illuminate\Foundation\Inspiring;
use Illuminate\Support\Facades\Artisan;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schedule;

Artisan::command('inspire', function () {
    $this->comment(Inspiring::quote());
})->purpose('Display an inspiring quote');

Schedule::command('agent:resume-waiting')->everyMinute();

Schedule::command('agent-runs:reconcile')->everyFiveMinutes()->withoutOverlapping();

// The only routine scheduler: records one time event per due routine slot
// and dispatches its run. Built-in routines (e.g. the Telegram digest) run
// through the same tick; do not add hardcoded per-feature crons here.
Schedule::command('routines:tick')->everyMinute()->withoutOverlapping();

Schedule::job(new RefreshMcpToolsJob)->hourly();

Schedule::command('trash:purge-expired')->daily()->withoutOverlapping();

Schedule::command('telescope:prune --hours=24')->daily();

// Keep expiration maintenance outside the mutation transaction. An unrelated
// expired receipt must never hold up a request trying to claim its own key.
Schedule::call(fn () => DB::table('work_request_replays')->where('expires_at', '<=', now())->delete())
    ->daily()->name('prune-api-replays')->withoutOverlapping();

Schedule::call(function () {
    $dir = storage_path('app/public/charts');
    if (! is_dir($dir)) {
        return;
    }
    $cutoff = now()->subDays(7)->getTimestamp();
    foreach (glob($dir.'/*.png') as $file) {
        if (filemtime($file) < $cutoff) {
            unlink($file);
        }
    }
})->daily()->name('cleanup-charts');

Schedule::call(function () {
    $dir = storage_path('app/public/svg');
    if (! is_dir($dir)) {
        return;
    }
    $cutoff = now()->subDays(7)->getTimestamp();
    foreach (glob($dir.'/*.png') as $file) {
        if (filemtime($file) < $cutoff) {
            unlink($file);
        }
    }
})->daily()->name('cleanup-svg');
