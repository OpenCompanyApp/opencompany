<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /** Keep existing explicit administrator grants at tool scope. */
    public function up(): void
    {
        Schema::table('policy_grants', function (Blueprint $table): void {
            $table->string('exact_call', 64)->nullable();
        });

        if (DB::getDriverName() === 'pgsql') {
            DB::statement("ALTER TABLE policy_grants ADD CONSTRAINT policy_grants_exact_call_check CHECK (exact_call ~ '^[0-9a-f]{64}$')");
        }
    }

    public function down(): void
    {
        // Dropping the pin must never turn call-specific approval into
        // unrestricted authority for the same tool.
        DB::table('policy_grants')->whereNotNull('exact_call')->delete();
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE policy_grants DROP CONSTRAINT IF EXISTS policy_grants_exact_call_check');
        }

        Schema::table('policy_grants', function (Blueprint $table): void {
            $table->dropColumn('exact_call');
        });
    }
};
