<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Support\Facades\DB;

return new class extends Migration
{
    public function up(): void
    {
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge', 'trash'))");
        }
    }

    public function down(): void
    {
        DB::table('approval_requests')->where('type', 'trash')->delete();
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge'))");
        }
    }
};
