<?php

namespace App\Domain\Integrations\Application;

use App\Models\IntegrationSetting;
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
        return [
            'id' => $provider,
            'definition' => $this->definition($category, $provider),
            'setting' => $this->accounts->findSetting($provider, $account),
        ];
    }

    /** @param array<string, mixed> $config */
    public function save(string $provider, ?bool $enabled, array $config, ?string $account = null): IntegrationSetting
    {
        return $this->config->save($provider, $account, $enabled, $config);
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
