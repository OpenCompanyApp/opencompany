<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Portable model metadata for embedding and reranking choices. */
class MemoryModelResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => $this->resource['id'],
            'provider' => $this->resource['provider'],
            'provider_name' => $this->resource['providerName'],
            'model' => $this->resource['model'],
            'name' => $this->resource['name'],
            'configured' => $this->resource['configured'],
            'type' => $this->resource['type'],
            'downloaded' => $this->resource['downloaded'] ?? null,
            'size' => $this->resource['size'] ?? null,
            'parameters' => $this->resource['parameters'] ?? null,
            'memory' => $this->resource['memory'] ?? null,
            'dimensions' => $this->resource['dimensions'] ?? null,
            'context' => $this->resource['context'] ?? null,
            'description' => $this->resource['description'] ?? null,
        ];
    }
}
