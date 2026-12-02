<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Domain\Web\Enums\WebCapability;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Projects legacy settings into the typed, integration-free admin contract. */
class SettingsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $settings = $this->resource;
        $organization = $settings['organization'];
        $agents = $settings['agents'];
        $notifications = $settings['notifications'];
        $web = $settings['web'];

        return [
            'organization' => [
                'org_name' => (string) $organization['org_name'],
                'org_email' => (string) $organization['org_email'],
                'org_timezone' => (string) $organization['org_timezone'],
            ],
            'agents' => [
                'auto_spawn' => (bool) $agents['auto_spawn'],
                'budget_approval_threshold' => (float) $agents['budget_approval_threshold'],
            ],
            'notifications' => [
                'email_notifications' => (bool) $notifications['email_notifications'],
                'slack_notifications' => (bool) $notifications['slack_notifications'],
                'daily_summary' => (bool) $notifications['daily_summary'],
            ],
            'policies' => [
                'action_policies' => $this->actionPolicies($settings['policies']['action_policies']),
            ],
            'web_providers' => [
                'search' => $this->webProviderIds(WebCapability::Search),
                'fetch' => $this->webProviderIds(WebCapability::Fetch),
            ],
            'web' => [
                'web_search_default_provider' => (string) $web['web_search_default_provider'],
                'web_search_fallback_providers' => array_values((array) $web['web_search_fallback_providers']),
                'web_fetch_default_provider' => (string) $web['web_fetch_default_provider'],
                'web_fetch_fallback_providers' => array_values((array) $web['web_fetch_fallback_providers']),
                'web_fetch_allow_external' => (bool) $web['web_fetch_allow_external'],
                'web_cache_ttl_seconds' => (int) $web['web_cache_ttl_seconds'],
                'web_search_max_results' => (int) $web['web_search_max_results'],
                'web_fetch_max_chars' => (int) $web['web_fetch_max_chars'],
                'web_fetch_max_bytes' => (int) $web['web_fetch_max_bytes'],
                'web_allowed_domains' => array_values((array) $web['web_allowed_domains']),
                'web_blocked_domains' => array_values((array) $web['web_blocked_domains']),
                'web_language' => $web['web_language'],
                'web_country' => $web['web_country'],
                'web_recency' => $web['web_recency'],
            ],
        ];
    }

    /**
     * Returns only public catalog IDs, regardless of credential availability.
     *
     * @return list<string>
     */
    private function webProviderIds(WebCapability $capability): array
    {
        return array_keys(array_filter(config('web.providers', []), static fn (array $provider): bool => in_array(
            $capability->value,
            $provider['capabilities'] ?? [],
            true,
        )));
    }

    /**
     * Legacy writes did not validate nested policy records. Return typed
     * drafts even if an old record used an empty name or lacked a threshold.
     *
     * @return list<array{id: string, name: string, pattern: string, level: string, cost_threshold: ?float}>
     */
    private function actionPolicies(mixed $policies): array
    {
        $result = [];
        foreach ((array) $policies as $policy) {
            if (! is_array($policy) || ! is_scalar($policy['id'] ?? null)) {
                continue;
            }

            $threshold = $policy['costThreshold'] ?? null;
            $level = $policy['level'] ?? null;
            $result[] = [
                'id' => (string) $policy['id'],
                'name' => is_string($policy['name'] ?? null) ? $policy['name'] : '',
                'pattern' => is_string($policy['pattern'] ?? null) ? $policy['pattern'] : '',
                'level' => in_array($level, ['allow', 'require_approval', 'block'], true) ? $level : 'require_approval',
                'cost_threshold' => is_numeric($threshold) ? max(0.0, (float) $threshold) : null,
            ];
        }

        return $result;
    }
}
