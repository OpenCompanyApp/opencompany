<?php

namespace App\Services\Integrations;

use App\Models\IntegrationSetting;
use App\Models\Workspace;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

/**
 * Reads and writes workspace integration configuration.
 *
 * This service is the app boundary around the remaining app-owned settings
 * (AI providers, Telegram, chat adapters): masking, account aliases and
 * persisted enablement. The per-package configuration path was removed with
 * the integration package system; external systems become Connections with
 * vault-backed secrets (docs/planning/connections-events-routines.md).
 */
class IntegrationConfigResolver
{
    public function __construct(
        private IntegrationAccountResolver $accounts,
    ) {}

    /**
     * @return array<string, mixed>|null
     */
    public function show(string $id, ?string $account = null): ?array
    {
        $id = IntegrationIdentity::rawId($id);
        $available = IntegrationSetting::getAvailableIntegrations();
        if (! isset($available[$id])) {
            return null;
        }

        return $this->showStatic($id, $available[$id], $account);
    }

    /**
     * @return array{0: array<string, mixed>, 1: int}
     */
    public function update(Request $request, string $id, ?string $account = null): array
    {
        $id = IntegrationIdentity::rawId($id);
        $available = IntegrationSetting::getAvailableIntegrations();
        if (! isset($available[$id])) {
            return [['error' => 'Integration not found'], 404];
        }

        return [$this->updateStatic($request, $id, $available[$id], $account), 200];
    }

    /**
     * Read only the static AI-provider configuration shape. This deliberately
     * bypasses package providers with colliding slugs such as openai so the
     * model-runtime UI and API-tool integration UI cannot overwrite each other.
     *
     * @return array<string, mixed>|null
     */
    public function showAiProvider(string $id, ?string $account = null): ?array
    {
        $id = IntegrationIdentity::rawId($id);
        $available = IntegrationSetting::getAvailableIntegrations();
        if (! isset($available[$id]) || ($available[$id]['category'] ?? null) !== 'ai-models') {
            return null;
        }

        return $this->showStatic($id, $available[$id], $account);
    }

    /**
     * @return array{0: array<string, mixed>, 1: int}
     */
    public function updateAiProvider(Request $request, string $id, ?string $account = null): array
    {
        $id = IntegrationIdentity::rawId($id);
        $available = IntegrationSetting::getAvailableIntegrations();
        if (! isset($available[$id]) || ($available[$id]['category'] ?? null) !== 'ai-models') {
            return [['error' => 'AI provider not found'], 404];
        }

        return [$this->updateStatic($request, $id, $available[$id], $account), 200];
    }

    /**
     * @param  array<string, mixed>  $configFields
     * @return list<array<string, mixed>>
     */
    public static function buildStaticConfigSchema(array $configFields): array
    {
        $schema = [];
        foreach ($configFields as $key => $field) {
            $schema[] = [
                'key' => $key,
                'type' => match ($field['type']) {
                    'array' => 'string_list',
                    'agent_select' => 'text',
                    default => $field['type'],
                },
                'label' => $field['label'],
                'required' => $field['required'] ?? false,
                'placeholder' => $field['placeholder'] ?? null,
                'hint' => $field['hint'] ?? null,
            ];
        }

        return $schema;
    }

    /**
     * @param  array<string, mixed>  $info
     * @return array<string, mixed>
     */
    private function showStatic(string $id, array $info, ?string $account): array
    {
        $setting = $this->accounts->findSetting($id, $account);
        $configFields = $info['config_fields'] ?? null;

        if ($configFields) {
            $schema = self::buildStaticConfigSchema($configFields);

            return [
                'id' => $id,
                'name' => $info['name'],
                'description' => $info['description'],
                'icon' => $info['icon'] ?? 'ph:gear',
                'enabled' => $setting ? $setting->enabled : false,
                'config' => $this->readConfig($schema, $setting),
                'configSchema' => $schema,
            ];
        }

        return [
            'id' => $id,
            'name' => $info['name'],
            'description' => $info['description'],
            'icon' => $info['icon'] ?? 'ph:gear',
            'models' => $info['models'] ?? null,
            'defaultUrl' => $info['default_url'] ?? null,
            'apiFormat' => $info['api_format'] ?? null,
            'apiKeyUrl' => $info['api_key_url'] ?? null,
            'enabled' => $setting ? $setting->enabled : false,
            'config' => [
                'apiKey' => $setting?->getMaskedApiKey(),
                'url' => $setting?->getConfigValue('url') ?? ($info['default_url'] ?? ''),
                'defaultModel' => $setting?->getConfigValue('default_model') ?? array_key_first($info['models'] ?? []),
            ],
        ];
    }

    /**
     * @param  list<array<string, mixed>>  $schema
     * @return array<string, mixed>
     */
    private function readConfig(array $schema, ?IntegrationSetting $setting): array
    {
        $config = [];
        foreach ($schema as $field) {
            $key = $field['key'];
            if ($field['type'] === 'secret' || $field['type'] === 'oauth_connect') {
                // Never return raw secrets to the browser. The masked value is
                // only a placeholder that lets update/test flows know an
                // existing secret may be reused.
                $config[$key] = $setting?->getMaskedValue($key);
            } else {
                $config[$key] = $setting?->getConfigValue($key, $field['default'] ?? null)
                    ?? ($field['default'] ?? null);
            }
        }

        return $config;
    }

    /**
     * @param  array<string, mixed>  $info
     * @return array<string, mixed>
     */
    private function updateStatic(Request $request, string $id, array $info, ?string $account): array
    {
        if ($configFields = ($info['config_fields'] ?? null)) {
            $data = $request->only(array_keys($configFields));
            foreach ($configFields as $key => $field) {
                if ($field['type'] === 'oauth_connect'
                    || ($field['type'] === 'secret' && (empty($data[$key]) || str_contains($data[$key], '*')))) {
                    unset($data[$key]);
                }
            }

            $setting = $this->save($id, $account, $request->boolean('enabled', true), $data);
        } else {
            $request->validate([
                'apiKey' => 'nullable|string',
                'url' => 'nullable|string|url',
                'defaultModel' => 'nullable|string',
                'enabled' => 'nullable|boolean',
            ]);

            $data = [];
            if ($request->input('apiKey') && ! str_contains($request->input('apiKey'), '*')) {
                $data['api_key'] = $request->input('apiKey');
            }
            if ($request->has('url')) {
                $data['url'] = $request->input('url') ?: ($info['default_url'] ?? '');
            }
            if ($request->has('defaultModel')) {
                $data['default_model'] = $request->input('defaultModel');
            }

            $setting = $this->save($id, $account, $request->has('enabled') ? $request->boolean('enabled') : null, $data);
        }

        return [
            'success' => true,
            'enabled' => $setting->enabled,
            'configured' => $setting->hasValidConfig(),
        ];
    }

    /**
     * Merge validated fields into a workspace account. Omitted credentials stay
     * in place. An explicit null removes the override and restores defaults.
     *
     * @param  array<string, mixed>  $data
     */
    public function save(string $id, ?string $account, ?bool $enabled, array $data, bool $requireExisting = false): IntegrationSetting
    {
        return DB::transaction(function () use ($id, $account, $enabled, $data, $requireExisting): IntegrationSetting {
            // Alias creation and default selection share this lock with v1
            // account commands, so a save cannot recreate a stale default.
            Workspace::query()->lockForUpdate()->findOrFail(workspace()->id);
            $setting = $this->accounts->findOrNewSetting($id, $account);
            abort_if($requireExisting && ! $setting->exists, 404);
            $setting->config = array_replace($setting->config ?? [], $data);
            if ($enabled !== null) {
                $setting->enabled = $enabled;
            }
            $setting->save();

            return $setting;
        });
    }
}
