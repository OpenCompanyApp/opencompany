<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        foreach (['data_tables', 'routines', 'workspace_files'] as $name) {
            Schema::table($name, function (Blueprint $table) use ($name): void {
                if ($name !== 'workspace_files') {
                    $table->softDeletes();
                } else {
                    $table->timestamp('purge_started_at')->nullable();
                }

                $table->index(['workspace_id', 'deleted_at', 'id']);
            });
        }
    }

    public function down(): void
    {
        foreach (['data_tables', 'routines', 'workspace_files'] as $name) {
            Schema::table($name, function (Blueprint $table) use ($name): void {
                $table->dropIndex(['workspace_id', 'deleted_at', 'id']);
                if ($name !== 'workspace_files') {
                    $table->dropSoftDeletes();
                } else {
                    $table->dropColumn('purge_started_at');
                }
            });
        }
    }
};
