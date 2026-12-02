<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Support\Facades\DB;

return new class extends Migration
{
    public function up(): void
    {
        // Match the history keyset, including records that only have the legacy timestamp.
        DB::statement('CREATE INDEX messages_effective_time_page_idx ON messages (channel_id, (coalesce(created_at, "timestamp")), id)');
    }

    public function down(): void
    {
        DB::statement('DROP INDEX messages_effective_time_page_idx');
    }
};
