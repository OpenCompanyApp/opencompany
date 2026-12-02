<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use App\Models\WorkspaceDisk;
use Illuminate\Http\Request;

/** Shows editable connection fields and credential presence to authorized admins. */
class DiskConfigurationResource extends V1Resource
{
    /** @return array<string, string|bool|null> */
    public function toArray(Request $request): array
    {
        /** @var WorkspaceDisk $disk */
        $disk = $this->resource;
        $config = $disk->config ?? [];
        $text = static fn (mixed $value): ?string => is_scalar($value) ? (string) $value : null;

        return [
            'region' => $text($config['region'] ?? null),
            'bucket' => $text($config['bucket'] ?? null),
            'endpoint' => $this->publicEndpoint($text($config['endpoint'] ?? null)),
            'host' => $text($config['host'] ?? null),
            'port' => $text($config['port'] ?? null),
            'username' => $text($config['username'] ?? null),
            'root' => $text($config['root'] ?? null),
            'has_key' => ! empty($config['key']),
            'has_secret' => ! empty($config['secret']),
            'has_password' => ! empty($config['password']),
        ];
    }

    /** Legacy custom URLs can contain credentials. An omitted or hidden endpoint is retained on edit. */
    private function publicEndpoint(?string $endpoint): ?string
    {
        $parts = $endpoint === null ? false : parse_url($endpoint);
        if (! is_array($parts) || ! isset($parts['host']) || array_intersect(['user', 'pass', 'query', 'fragment'], array_keys($parts)) !== []) {
            return null;
        }

        return $endpoint;
    }
}
