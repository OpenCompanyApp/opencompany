<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('tasks', fn (Blueprint $table) => $table->index(
            ['workspace_id', 'parent_task_id', 'created_at', 'id'], 'work_tasks_page',
        ));
        // Legacy Telegram traces order equal-time steps by the table's
        // physical order. The v1 list adds its own ID tie-breaker.
        Schema::table('task_steps', fn (Blueprint $table) => $table->index(
            ['task_id', 'created_at'], 'work_task_steps_page',
        ));
        Schema::table('approval_requests', fn (Blueprint $table) => $table->index(
            ['workspace_id', 'created_at', 'id'], 'work_approvals_page',
        ));
        Schema::table('agent_runs', fn (Blueprint $table) => $table->index(
            ['workspace_id', 'created_at', 'id'], 'work_agent_runs_page',
        ));
    }

    public function down(): void
    {
        Schema::table('agent_runs', fn (Blueprint $table) => $table->dropIndex('work_agent_runs_page'));
        Schema::table('approval_requests', fn (Blueprint $table) => $table->dropIndex('work_approvals_page'));
        Schema::table('task_steps', fn (Blueprint $table) => $table->dropIndex('work_task_steps_page'));
        Schema::table('tasks', fn (Blueprint $table) => $table->dropIndex('work_tasks_page'));
    }
};
