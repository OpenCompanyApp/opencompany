<?php

namespace Database\Seeders\E2E;

use App\Models\McpServer;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Seeds a local MCP definition that can be edited without contacting a remote server. */
final class IntegrationsSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::query()->where('slug', 'test-workspace')->firstOrFail();

        McpServer::query()->firstOrCreate(
            ['workspace_id' => $workspace->id, 'slug' => 'reference_mcp'],
            [
                'id' => (string) Str::uuid(),
                'name' => 'Reference MCP',
                'url' => 'https://mcp.example.test/mcp',
                'auth_type' => 'none',
                'enabled' => true,
                'timeout' => 30,
                'discovered_tools' => [['name' => 'fixture_tool', 'description' => 'Fixture tool']],
                'tools_discovered_at' => now(),
            ],
        );
    }
}
