<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('message_attachments', function (Blueprint $table): void {
            // Historical attachments get their channel through their message.
            // New staged uploads have an explicit parent before they can be claimed.
            $table->string('message_id')->nullable()->change();
            $table->string('channel_id')->nullable()->index();
            $table->foreign('channel_id')->references('id')->on('channels')->cascadeOnDelete();
        });
    }

    public function down(): void
    {
        DB::table('message_attachments')->whereNull('message_id')->delete();
        Schema::table('message_attachments', function (Blueprint $table): void {
            $table->dropForeign(['channel_id']);
            $table->dropColumn('channel_id');
            $table->string('message_id')->nullable(false)->change();
        });
    }
};
