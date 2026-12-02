<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/**
 * Stable documentation fields. Embedded tool schemas and return contracts are
 * user-facing documentation data, so their property names remain verbatim.
 */
final class ToolCatalogResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'groups' => array_map($this->group(...), $this->resource['groups']),
            'static_docs' => $this->resource['staticDocs'],
        ];
    }

    /**
     * @param  array<string, mixed>  $group
     * @return array<string, mixed>
     */
    private function group(array $group): array
    {
        return [
            'name' => $group['name'],
            'description' => $group['description'],
            'icon' => $group['icon'],
            'logo' => $group['logo'] ?? null,
            'is_integration' => $group['isIntegration'],
            'enabled' => $group['enabled'] ?? null,
            'code_namespace' => $group['codeNamespace'] ?? null,
            'script_docs' => $group['scriptDocs'] ?? null,
            'tools' => array_map($this->tool(...), $group['tools'] ?? []),
        ];
    }

    /**
     * @param  array<string, mixed>  $tool
     * @return array<string, mixed>
     */
    private function tool(array $tool): array
    {
        return [
            'slug' => $tool['slug'],
            'name' => $tool['name'],
            'description' => $tool['description'],
            'full_description' => $tool['fullDescription'] ?? null,
            'type' => $tool['type'],
            'icon' => $tool['icon'],
            'code_function' => $tool['codeFunction'] ?? null,
            'returns' => (object) $tool['returns'],
            'parameters' => array_map($this->parameter(...), $tool['parameters']),
        ];
    }

    /**
     * @param  array<string, mixed>  $parameter
     * @return array<string, mixed>
     */
    private function parameter(array $parameter): array
    {
        return [
            'name' => $parameter['name'],
            'type' => $parameter['type'],
            'required' => (bool) $parameter['required'],
            'description' => $parameter['description'] ?? null,
            'enum' => isset($parameter['enum']) ? array_values($parameter['enum']) : null,
            'items' => isset($parameter['items']) ? (object) $parameter['items'] : null,
            'properties' => isset($parameter['properties']) ? (object) $parameter['properties'] : null,
        ];
    }
}
