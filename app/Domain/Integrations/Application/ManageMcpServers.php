<?php

namespace App\Domain\Integrations\Application;

use App\Services\Mcp\McpServerRegistrar;
use App\Models\AgentPermission;
use App\Models\McpServer;
use App\Services\Mcp\McpClient;
use App\Services\Mcp\McpToolProvider;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Collection;
use Illuminate\Support\Str;
use App\Agents\Tools\External\ToolProviderRegistry;

/**
 * Workspace-facing MCP server management use cases.
 *
 * The MCP client/proxy/runtime classes remain infrastructure adapters. This
 * application service owns OpenCompany's workspace policy around local MCP
 * server records: stable slugs, masked secret preservation, discovery cache
 * refreshes, and cleanup of permission rows that reference generated MCP tool
 * slugs.
 */
class ManageMcpServers
{
    /**
     * Return workspace MCP servers in the API shape used by the settings UI.
     *
     * @return Collection<int, array<string, mixed>>
     */
    public function list(): Collection
    {
        return $this->query()->get()
            ->map(fn (McpServer $server) => $this->format($server));
    }

    /** @return Builder<McpServer> */
    public function query(): Builder
    {
        return McpServer::forWorkspace()->orderBy('name')->orderBy('id');
    }

    /** Resolve records through the active workspace, including for commands. */
    public function find(string $id): McpServer
    {
        return McpServer::forWorkspace()->findOrFail($id);
    }

    /**
     * Create a workspace MCP server and attempt initial tool discovery.
     *
     * @param  array<string, mixed>  $data
     * @return array{server: array<string, mixed>, warning?: string}
     */
    public function create(array $data): array
    {
        $result = $this->register($data);
        $result['server'] = $this->format($result['server']);

        return $result;
    }

    /**
     * Persist the definition even when the remote server cannot be discovered.
     *
     * @param  array<string, mixed>  $data
     * @return array{server: McpServer, warning?: string}
     */
    public function register(array $data): array
    {
        $server = McpServer::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => workspace()->id,
            'name' => $data['name'],
            'slug' => $this->uniqueSlug($data['name']),
            'url' => $data['url'],
            'auth_type' => $data['auth_type'] ?? 'none',
            'auth_config' => $data['auth_config'] ?? null,
            'timeout' => $data['timeout'] ?? 30,
            'icon' => $data['icon'] ?? 'ph:plug',
            'description' => $data['description'] ?? null,
            'enabled' => false,
        ]);

        try {
            $this->discoverInitial($server);
            McpServerRegistrar::register(app(ToolProviderRegistry::class), $server->fresh());
        } catch (\Throwable $e) {
            return [
                'server' => $server,
                'warning' => 'Server created but tool discovery failed: '.$e->getMessage(),
            ];
        }

        return ['server' => $server->refresh()];
    }

    /**
     * Return one workspace MCP server in API shape.
     *
     * @return array<string, mixed>
     */
    public function show(string $id): array
    {
        return $this->format($this->find($id));
    }

    /**
     * Update a workspace MCP server while preserving masked secrets.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    public function update(string $id, array $data): array
    {
        return $this->format($this->updateDefinition($id, $data));
    }

    /**
     * Update the local definition and keep the process registry in sync.
     *
     * @param  array<string, mixed>  $data
     */
    public function updateDefinition(string $id, array $data, bool $preserveLegacyMasks = true): McpServer
    {
        $server = $this->find($id);
        $updates = array_filter($data, fn (mixed $value) => $value !== null);

        if ($preserveLegacyMasks && isset($updates['auth_config']) && is_array($updates['auth_config'])) {
            foreach ($updates['auth_config'] as $key => $value) {
                if (is_string($value) && str_contains($value, '*')) {
                    $existing = $server->auth_config ?? [];
                    $updates['auth_config'][$key] = $existing[$key] ?? $value;
                }
            }
        }

        if (! $preserveLegacyMasks) {
            if (array_key_exists('description', $data)) {
                $updates['description'] = $data['description'];
            }
            $typeChanged = isset($updates['auth_type']) && $updates['auth_type'] !== $server->auth_type;
            if ($typeChanged || isset($updates['auth_config'])) {
                $existing = $typeChanged ? [] : ($server->auth_config ?? []);
                $updates['auth_config'] = array_replace($existing, $updates['auth_config'] ?? []);
            }
        }

        $server->update($updates);
        $this->syncRegistration($server->refresh());

        return $server;
    }

    /**
     * Delete a workspace MCP server and remove generated permission references.
     */
    public function delete(string $id): void
    {
        $server = $this->find($id);
        $appName = 'mcp_'.$server->slug;

        AgentPermission::where('scope_type', 'integration')
            ->where('scope_key', $appName)
            ->whereHas('agent', fn ($query) => $query->where('workspace_id', $server->workspace_id))
            ->delete();

        $toolSlugs = $server->getToolSlugs();
        if ($toolSlugs !== []) {
            AgentPermission::where('scope_type', 'tool')
                ->whereIn('scope_key', $toolSlugs)
                ->whereHas('agent', fn ($query) => $query->where('workspace_id', $server->workspace_id))
                ->delete();
        }

        McpServerRegistrar::forget(app(ToolProviderRegistry::class), $server);
        $server->delete();
    }

    /**
     * Keep this process's MCP provider in step with the row (other workers
     * pick it up at boot; createTool re-reads the row at call time anyway).
     */
    private function syncRegistration(McpServer $server): void
    {
        $registry = app(ToolProviderRegistry::class);
        $server->enabled && $server->discovered_tools !== null
            ? McpServerRegistrar::register($registry, $server)
            : McpServerRegistrar::forget($registry, $server);
    }

    /**
     * Test an MCP connection without mutating the saved server.
     *
     * @param  array<string, mixed>  $overrides
     * @return array<string, mixed>
     */
    public function testConnection(string $id, array $overrides = []): array
    {
        $server = $this->find($id);
        $testServer = new McpServer([
            'url' => $overrides['url'] ?? $server->url,
            'auth_type' => $overrides['auth_type'] ?? $server->auth_type,
            'auth_config' => $overrides['auth_config'] ?? $server->auth_config,
            'timeout' => $overrides['timeout'] ?? $server->timeout,
        ]);

        try {
            return [
                'success' => true,
                'serverInfo' => McpClient::fromServer($testServer)->initialize(),
            ];
        } catch (\Throwable $e) {
            return [
                'success' => false,
                'error' => $e->getMessage(),
            ];
        }
    }

    /**
     * Test a new MCP server definition before it has been persisted.
     *
     * This deliberately avoids creating a workspace record or writing discovered
     * tools. The caller owns validating the shape before passing it in.
     *
     * @param  array<string, mixed>  $config
     * @return array<string, mixed>
     */
    public function testUnsavedConnection(array $config): array
    {
        $testServer = new McpServer([
            'url' => $config['url'],
            'auth_type' => $config['auth_type'] ?? 'none',
            'auth_config' => $config['auth_config'] ?? null,
            'timeout' => $config['timeout'] ?? 30,
        ]);

        try {
            return [
                'success' => true,
                'serverInfo' => McpClient::fromServer($testServer)->initialize(),
            ];
        } catch (\Throwable $e) {
            return [
                'success' => false,
                'error' => $e->getMessage(),
            ];
        }
    }

    /**
     * Refresh one server's discovered tool cache.
     *
     * @return array<string, mixed>
     */
    public function refreshTools(string $id): array
    {
        $server = $this->find($id);
        $tools = $this->refreshDiscoveryCache($server);

        return [
            'success' => true,
            'toolCount' => count($tools),
            'tools' => collect($tools)->map(fn (array $tool) => [
                'name' => $tool['name'],
                'description' => Str::limit($tool['description'] ?? '', 120),
            ]),
        ];
    }

    /**
     * @return array<string, mixed>
     */
    private function format(McpServer $server): array
    {
        return [
            'id' => $server->id,
            'name' => $server->name,
            'slug' => $server->slug,
            'url' => $server->url,
            'enabled' => $server->enabled,
            'authType' => $server->auth_type,
            'auth_type' => $server->auth_type,
            'maskedAuth' => $server->getMaskedAuthValue(),
            'icon' => $server->icon,
            'description' => $server->description,
            'timeout' => $server->timeout,
            'toolCount' => count($server->discovered_tools ?? []),
            'tools' => collect($server->discovered_tools ?? [])->map(fn (array $tool) => [
                'name' => $tool['name'],
                'description' => Str::limit($tool['description'] ?? '', 120),
            ]),
            'toolsDiscoveredAt' => $server->tools_discovered_at?->toIso8601String(),
            'isStale' => $server->isToolDiscoveryStale(),
            'createdAt' => $server->created_at?->toIso8601String(),
        ];
    }

    private function uniqueSlug(string $name): string
    {
        $baseSlug = Str::slug($name, '_');
        $slug = $baseSlug;
        $counter = 1;

        while (McpServer::forWorkspace()->where('slug', $slug)->exists()) {
            $slug = $baseSlug.'_'.$counter++;
        }

        return $slug;
    }

    /**
     * @return array<int, array<string, mixed>>
     */
    private function discoverInitial(McpServer $server): array
    {
        $client = McpClient::fromServer($server);
        $serverInfo = $client->initialize();
        $tools = $client->listTools();

        $server->update([
            'server_info' => $serverInfo,
            'discovered_tools' => $tools,
            'tools_discovered_at' => now(),
            'enabled' => true,
        ]);

        return $tools;
    }

    /**
     * @return array<int, array<string, mixed>>
     */
    private function refreshDiscoveryCache(McpServer $server): array
    {
        $tools = McpClient::fromServer($server)->listTools();

        $server->update([
            'discovered_tools' => $tools,
            'tools_discovered_at' => now(),
        ]);

        return $tools;
    }
}
