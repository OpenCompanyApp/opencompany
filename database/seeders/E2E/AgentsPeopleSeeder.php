<?php

namespace Database\Seeders\E2E;

use App\Domain\Knowledge\Application\CreateAgentIdentityTree;
use App\Models\IntegrationSetting;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Adds a manager relationship and editable prompt files to the shared browser fixture. */
class AgentsPeopleSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::query()->where('slug', 'test-workspace')->firstOrFail();
        $agent = $workspace->agents()->where('name', 'Test Agent')->firstOrFail();
        $owner = $workspace->members()->where('users.email', 'owner@example.test')->firstOrFail();
        $teammate = User::firstOrCreate(['email' => 'teammate@example.test'], [
            'id' => (string) Str::uuid(),
            'name' => 'Test Teammate',
            'type' => 'human',
        ]);
        if (! $workspace->members()->where('users.id', $teammate->id)->exists()) {
            $workspace->members()->attach($teammate, ['id' => (string) Str::uuid(), 'role' => 'member']);
        }

        $folder = app(CreateAgentIdentityTree::class)->handle($agent, [
            'IDENTITY' => "# Identity\n\n- **Name**: Test Agent",
        ]);
        $agent->update(['manager_id' => $owner->id, 'docs_folder_id' => $folder->id]);

        // This fixture never makes an inference request. A configured local model
        // is enough to exercise the spawn picker and the provisioning transaction.
        IntegrationSetting::query()->updateOrCreate([
            'workspace_id' => $workspace->id,
            'integration_id' => 'ollama',
            'account_alias' => '',
        ], [
            'enabled' => true,
            'id' => (string) Str::uuid(),
            'config' => ['url' => 'http://127.0.0.1:11434', 'models' => ['test-agent-model' => 'Test Agent Model']],
        ]);
    }
}
