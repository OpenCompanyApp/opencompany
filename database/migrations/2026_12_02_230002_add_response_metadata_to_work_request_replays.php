<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('work_request_replays', function (Blueprint $table): void {
            // Previous receipts were all JSON creations and carried no representation headers.
            $table->unsignedSmallInteger('status')->default(201);
            $table->json('headers')->nullable();
            $table->boolean('encrypted_body')->default(false);
        });
    }

    public function down(): void
    {
        Schema::table('work_request_replays', function (Blueprint $table): void {
            $table->dropColumn(['status', 'headers', 'encrypted_body']);
        });
    }
};
