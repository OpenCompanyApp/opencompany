<?php

namespace App\Http\Resources\V1\Integrations;

use App\Domain\Ai\Codex\CodexTokenStore;
use App\Domain\Integrations\Application\ManageProviderSettings;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Defines the configurable provider and its workspace-local public settings. */
class ProviderResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        ['id' => $id, 'definition' => $definition, 'setting' => $setting] = $this->resource;
        $fields = app(ManageProviderSettings::class)->fields($definition);
        $enabled = $setting->enabled ?? false;
        $configured = $setting?->hasValidConfig() ?? false;
        if ($id === 'codex') {
            // The directory carries connection presence only. Only a
            // platform operator can read or mutate the account itself.
            $token = CodexTokenStore::current();
            $enabled = $token !== null && ! $token->isExpired();
            $configured = $token !== null;
        }

        $config = [];
        $credentials = [];
        $schema = [];

        foreach ($fields as $key => $field) {
            $type = match ($field['type']) {
                'array' => 'string_list',
                'agent_select' => 'text',
                default => $field['type'],
            };
            $schema[] = [
                'key' => $key,
                'type' => $type,
                'label' => $field['label'],
                'required' => (bool) ($field['required'] ?? false),
                'placeholder' => $field['placeholder'] ?? null,
                'hint' => $field['hint'] ?? null,
            ];

            if ($type === 'secret' || $type === 'oauth_connect') {
                $credentials[$key] = filled($setting?->getConfigValue($key));

                continue;
            }

            $value = $setting?->getConfigValue($key) ?? ($field['default'] ?? null);
            if ($type === 'url' && is_string($value)) {
                $parts = parse_url($value);
                $value = $parts === false || isset($parts['user']) || isset($parts['query']) || isset($parts['fragment'])
                    ? null
                    : $value;
            }

            $config[$key] = $value;
        }

        return [
            'id' => $id,
            'name' => $definition['name'],
            'description' => $definition['description'],
            'icon' => $definition['icon'] ?? 'ph:gear',
            'api_format' => $definition['api_format'] ?? null,
            'api_key_url' => $definition['api_key_url'] ?? null,
            'models' => (object) ($setting?->getConfigValue('models') ?? $definition['models'] ?? []),
            'enabled' => $enabled,
            'configured' => $configured,
            'fields' => $schema,
            'config' => (object) $config,
            'credentials' => (object) $credentials,
        ];
    }
}
