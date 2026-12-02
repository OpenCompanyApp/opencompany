<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::create('work_request_replays', function (Blueprint $table): void {
            $table->string('scope_hash', 64)->primary();
            $table->string('payload_hash', 64);
            $table->text('body');
            $table->timestamp('expires_at')->index();
        });
    }

    public function down(): void
    {
        Schema::dropIfExists('work_request_replays');
    }
};
