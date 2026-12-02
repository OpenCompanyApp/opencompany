<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        // Both HTTP contracts record template instantiations on this counter.
        Schema::table('list_templates', static function (Blueprint $table): void {
            $table->unsignedInteger('usage_count')->default(0);
        });
    }

    public function down(): void
    {
        Schema::table('list_templates', static function (Blueprint $table): void {
            $table->dropColumn('usage_count');
        });
    }
};
