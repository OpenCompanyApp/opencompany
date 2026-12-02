<?php

namespace App\Http\Resources\V1\Agents;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Model choices for agent provisioning, without provider configuration or credentials. */
class AgentModelsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['models' => array_map(static fn (array $model) => [
            'id' => $model['id'],
            'provider' => $model['provider'],
            'provider_name' => $model['providerName'],
            'model' => $model['model'],
            'name' => $model['name'],
            'icon' => $model['icon'],
        ], $this->resource)];
    }
}
