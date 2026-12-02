<?php

namespace Database\Seeders\E2E;

use App\Models\Workspace;
use App\Models\WorkspaceDisk;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Adds the stable local disk used by the workspace-admin browser contract. */
class WorkspaceAdminSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::query()->where('slug', 'test-workspace')->firstOrFail();

        WorkspaceDisk::firstOrCreate([
            'workspace_id' => $workspace->id,
            'name' => 'Fixture local disk',
        ], [
            'id' => (string) Str::uuid(),
            'driver' => 'local',
            'is_default' => true,
            'enabled' => true,
        ]);
    }
}
