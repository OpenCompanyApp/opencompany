<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('documents', function (Blueprint $table): void {
            // Give existing rows a persisted starting revision. The API/VFS
            // token also includes the row ID, so their tokens stay distinct.
            $table->uuid('revision')->default('00000000-0000-0000-0000-000000000000');
        });
    }

    public function down(): void
    {
        Schema::table('documents', function (Blueprint $table): void {
            $table->dropColumn('revision');
        });
    }
};
