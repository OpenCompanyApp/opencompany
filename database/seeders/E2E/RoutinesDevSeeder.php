<?php

namespace Database\Seeders\E2E;

use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/**
 * An inactive legacy script in the shared browser fixture. Its archived
 * source remains inspectable even when a backend cannot execute that runtime.
 */
final class RoutinesDevSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $agent = User::where('workspace_id', $workspace->id)->where('name', 'Test Agent')->firstOrFail();

        Routine::updateOrCreate([
            'id' => '60b7444a-c6e9-4ebe-9db5-53b979f7ade2',
            'workspace_id' => $workspace->id,
        ], [
            'name' => 'Archived script fixture',
            'kind' => Routine::KIND_SCRIPT,
            'agent_id' => $agent->id,
            'created_by_id' => $workspace->owner_id,
            'script' => "  legacy_fixture = true\n",
            'cron_expression' => '0 9 * * *',
            'timezone' => 'UTC',
            'is_active' => false,
        ]);

        // A separate agent routine lets the list display both kinds without
        // making any provider calls during the seed.
        Routine::firstOrCreate([
            'workspace_id' => $workspace->id,
            'name' => 'Daily summary fixture',
        ], [
            'id' => (string) Str::uuid(),
            'agent_id' => $agent->id,
            'created_by_id' => $workspace->owner_id,
            'instructions' => 'Summarize yesterday.',
            'cron_expression' => '0 9 * * *',
            'timezone' => 'UTC',
            'is_active' => false,
        ]);
    }
}
