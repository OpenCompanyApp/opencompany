<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('approval_requests', function (Blueprint $table): void {
            $table->timestamp('expires_at')->nullable();
            $table->timestamp('purge_completed_at')->nullable();
            $table->index(['status', 'expires_at'], 'approval_expiry');
        });

        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check, DROP CONSTRAINT approval_requests_status_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge')), ADD CONSTRAINT approval_requests_status_check CHECK (status IN ('pending', 'approved', 'rejected', 'expired'))");
        }

        foreach (['workspace_files', 'data_tables', 'routines'] as $name) {
            Schema::table($name, function (Blueprint $table): void {
                // A restore clears this pointer. An approval from a previous
                // visit to the trash cannot authorize a purge of the same ID.
                $table->string('purge_approval_id')->nullable()->references('id')->on('approval_requests')->nullOnDelete();
            });
        }
    }

    public function down(): void
    {
        foreach (['workspace_files', 'data_tables', 'routines'] as $name) {
            Schema::table($name, fn (Blueprint $table) => $table->dropConstrainedForeignId('purge_approval_id'));
        }

        DB::table('approval_requests')->where('type', 'purge')->delete();
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check, DROP CONSTRAINT approval_requests_status_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access')), ADD CONSTRAINT approval_requests_status_check CHECK (status IN ('pending', 'approved', 'rejected'))");
        }

        Schema::table('approval_requests', function (Blueprint $table): void {
            $table->dropIndex('approval_expiry');
            $table->dropColumn(['expires_at', 'purge_completed_at']);
        });
    }
};
