<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Support\Facades\DB;

/** Bring the PostgreSQL status constraint into line with the workspace pause command. */
return new class extends Migration
{
    private const ACTIVE_STATUSES = "'idle', 'working', 'offline', 'sleeping', 'awaiting_approval', 'awaiting_delegation'";

    public function up(): void
    {
        if (DB::getDriverName() !== 'pgsql') {
            return;
        }

        // Pause All has always used a distinct agent status. The runtime
        // preserves it until Resume All restores normal scheduling.
        DB::statement('ALTER TABLE users DROP CONSTRAINT IF EXISTS users_status_check');
        DB::statement("ALTER TABLE users ADD CONSTRAINT users_status_check CHECK (
            status IN (".self::ACTIVE_STATUSES.") OR (type = 'agent' AND status = 'paused')
        )");
    }

    public function down(): void
    {
        if (DB::getDriverName() !== 'pgsql') {
            return;
        }

        // Convert paused agents before restoring the old set of allowed values.
        DB::table('users')->where('type', 'agent')->where('status', 'paused')->update(['status' => 'idle']);
        DB::statement('ALTER TABLE users DROP CONSTRAINT IF EXISTS users_status_check');
        DB::statement('ALTER TABLE users ADD CONSTRAINT users_status_check CHECK (status IN ('.self::ACTIVE_STATUSES.'))');
    }
};
