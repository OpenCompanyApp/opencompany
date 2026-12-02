<?php

namespace Database\Seeders\E2E;

use App\Models\ApprovalRequest;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Tasks and approvals used by the backend-neutral work browser flows. */
class WorkSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $owner = User::where('email', 'owner@example.test')->firstOrFail();
        $agent = User::where('workspace_id', $workspace->id)->where('name', 'Test Agent')->firstOrFail();

        // Each theme project mutates its own records so the browser tests can run in parallel.
        foreach (['Light', 'Dark'] as $mode) {
            $task = Task::firstOrCreate([
                'workspace_id' => $workspace->id,
                'title' => "Review onboarding checklist ($mode)",
            ], [
                'id' => (string) Str::uuid(),
                'requester_id' => $owner->id,
                'description' => 'Check the migration notes.',
                'source' => Task::SOURCE_MANUAL,
            ]);
            $task->steps()->firstOrCreate(['description' => 'Read the migration notes'], ['id' => (string) Str::uuid()]);
            Task::firstOrCreate([
                'workspace_id' => $workspace->id,
                'title' => "Check permissions ($mode)",
            ], [
                'id' => (string) Str::uuid(),
                'requester_id' => $owner->id,
                'parent_task_id' => $task->id,
                'source' => Task::SOURCE_MANUAL,
            ]);

            ApprovalRequest::firstOrCreate([
                'workspace_id' => $workspace->id,
                'title' => "Review access request ($mode)",
            ], [
                'id' => (string) Str::uuid(),
                'requester_id' => $agent->id,
                'type' => 'access',
                'description' => 'Read the onboarding notes.',
                'status' => 'pending',
                'tool_execution_context' => [
                    'vfs_approval' => ['subject' => 'onboarding/notes.md', 'approval_tool' => 'read'],
                ],
            ]);
        }
    }
}
