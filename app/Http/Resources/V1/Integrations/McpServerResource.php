<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\McpServer;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

/**
 * Workspace MCP metadata. Provider credentials and raw remote responses are
 * excluded. URLs can carry credentials, so query and user info stay private.
 */
class McpServerResource extends V1Resource
{
    public function __construct(McpServer $server, private readonly ?bool $discoveredOnCreate = null)
    {
        parent::__construct($server);
    }

    public function toArray(Request $request): array
    {
        /** @var McpServer $server */
        $server = $this->resource;
        $url = parse_url($server->url);
        $hasPrivateUrlParts = isset($url['user']) || isset($url['pass']) || isset($url['query']) || isset($url['fragment']);
        $authType = $server->auth_type ?? 'none';
        $maskedValue = $server->getMaskedAuthValue();

        return [
            'id' => (string) $server->id,
            'name' => $server->name,
            'slug' => $server->slug,
            'url' => $hasPrivateUrlParts ? null : $server->url,
            'enabled' => $server->enabled,
            'auth_type' => $authType,
            'auth_configured' => $maskedValue !== null,
            'auth_last_four' => $maskedValue !== null && $maskedValue !== '****' ? substr($maskedValue, -4) : null,
            'header_name' => $authType === 'header' ? ($server->auth_config['header_name'] ?? null) : null,
            'icon' => $server->icon,
            'description' => $server->description,
            'timeout' => (int) $server->timeout,
            'tools' => array_values(array_map(fn (array $tool) => [
                'name' => $tool['name'],
                'description' => Str::limit($tool['description'] ?? '', 120),
            ], $server->discovered_tools ?? [])),
            'tools_discovered_at' => self::timestamp($server->tools_discovered_at),
            'tools_stale' => $server->isToolDiscoveryStale(),
            'created_at' => self::timestamp($server->created_at),
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        parent::withResponse($request, $response);
        if ($this->discoveredOnCreate !== null) {
            $response->setStatusCode(201)->headers->set('MCP-Discovery', $this->discoveredOnCreate ? 'complete' : 'failed');
        }
    }
}
