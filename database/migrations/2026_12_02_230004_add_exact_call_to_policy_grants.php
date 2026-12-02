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
    }

    public function down(): void
    {
        // Dropping the pin must never turn call-specific approval into
        // unrestricted authority for the same tool.
        DB::table('policy_grants')->whereNotNull('exact_call')->delete();
        Schema::table('policy_grants', function (Blueprint $table): void {
            $table->dropColumn('exact_call');
        });
    }
};
