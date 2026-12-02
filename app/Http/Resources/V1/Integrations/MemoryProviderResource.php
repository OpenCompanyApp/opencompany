<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Public model choices and credential availability for conversation summaries. */
class MemoryProviderResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => $this->resource['id'],
            'name' => $this->resource['name'],
            'icon' => $this->resource['icon'],
            'configured' => $this->resource['configured'],
            'models' => $this->resource['models'],
        ];
    }
}
