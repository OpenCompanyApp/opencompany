<?php

namespace App\Domain\Integrations\Application;

use App\Models\IntegrationSetting;
use App\Models\User;
use App\Services\Ai\ModelRuntimeCatalog;
use App\Services\Integrations\IntegrationAccountResolver;
use App\Services\Integrations\IntegrationConfigResolver;

/**
 * Connects the installation's provider catalogs to workspace configuration.
 * Runtime requests and credentials remain in the existing integration services.
 */
class ManageProviderSettings
{
    public function __construct(
        private readonly IntegrationAccountResolver $accounts,
        private readonly IntegrationConfigResolver $config,
        private readonly ModelRuntimeCatalog $models,
    ) {}

    /** @return array<string, array<string, mixed>> */
    public function definitions(string $category): array
    {
        return array_filter(
            IntegrationSetting::getAvailableIntegrations(),
            fn (array $info): bool => ($info['category'] ?? null) === $category,
        );
    }

    /** @return list<array{id: string, definition: array<string, mixed>, setting: IntegrationSetting|null}> */
    public function list(string $category): array
    {
        $definitions = $this->definitions($category);
        $settings = IntegrationSetting::forWorkspace()->whereIn('integration_id', array_keys($definitions))
            ->default()->get()->keyBy('integration_id');

        return array_map(fn (string $id): array => [
            'id' => $id,
            'definition' => $definitions[$id],
            'setting' => $settings->get($id),
        ], array_keys($definitions));
    }

    /** @return array<string, mixed> */
    public function definition(string $category, string $provider): array
    {
        $definition = $this->definitions($category)[$provider] ?? null;
        abort_if($definition === null, 404);

        return $definition;
    }

    /**
     * @param array<string, mixed> $definition
     * @return array<string, array<string, mixed>>
     */
    public function fields(array $definition): array
    {
        return $definition['config_fields'] ?? [
            'api_key' => ['type' => 'secret', 'label' => 'API Key'],
            'url' => ['type' => 'url', 'label' => 'API URL', 'default' => $definition['default_url'] ?? null],
            'default_model' => ['type' => 'text', 'label' => 'Default Model', 'default' => array_key_first($definition['models'] ?? [])],
        ];
    }

    /** @return array<string, mixed> */
    public function describe(string $category, string $provider, ?string $account = null): array
    {
        $definition = $this->definition($category, $provider);
        $setting = $this->accounts->findSetting($provider, $account);
        abort_if($account !== null && $setting === null, 404);

        return ['id' => $provider, 'definition' => $definition, 'setting' => $setting];
    }

    /** @param array<string, mixed> $config */
    public function save(string $provider, ?bool $enabled, array $config, ?string $account = null): IntegrationSetting
    {
        if (isset($config['default_agent_id'])) {
            // An integration can route only to a teammate in this workspace.
            User::query()->where('workspace_id', workspace()->id)->where('type', 'agent')
                ->findOrFail($config['default_agent_id']);
        }

        return $this->config->save($provider, $account, $enabled, $config, requireExisting: $account !== null);
    }

    /**
     * Refresh the model list for a provider and retain it on the default account.
     * An empty remote result leaves the previous list in place.
     *
     * @return array<string, string>
     */
    public function refreshModels(string $provider): array
    {
        $models = $this->models->fetchProviderModels($provider);
        if ($models !== [] && ($setting = $this->accounts->findSetting($provider))) {
            $setting->setConfigValue('models', $models);
            $setting->save();
        }

        return $models;
    }
}
