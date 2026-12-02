<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Disk metadata and editable public configuration. No part of a credential is serialized. */
class DiskResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $disk = $this->resource;
        $config = $disk->config ?? [];

        return [
            'id' => (string) $disk->id,
            'name' => $disk->name,
            'driver' => $disk->driver,
            'is_default' => $disk->is_default,
            'enabled' => $disk->enabled,
            'file_count' => $disk->files_count ?? $disk->files()->count(),
            'created_at' => self::timestamp($disk->created_at),
            'config' => [
                'region' => $config['region'] ?? null,
                'bucket' => $config['bucket'] ?? null,
                'endpoint' => $config['endpoint'] ?? null,
                'host' => $config['host'] ?? null,
                'port' => isset($config['port']) ? (int) $config['port'] : null,
                'username' => $config['username'] ?? null,
                'root' => $config['root'] ?? null,
                'has_key' => ! empty($config['key']),
                'has_secret' => ! empty($config['secret']),
                'has_password' => ! empty($config['password']),
                'has_private_key' => ! empty($config['private_key']),
            ],
        ];
    }
}
