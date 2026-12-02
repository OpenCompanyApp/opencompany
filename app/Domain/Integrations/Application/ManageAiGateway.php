<?php

namespace App\Domain\Integrations\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\AiGatewayApiKey;
use App\Models\IntegrationSetting;
use App\Models\User;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/**
 * Owns workspace gateway exposure and key lifecycle for both HTTP contracts.
 * Provider credentials and the OpenAI-compatible inference API live elsewhere.
 */
class ManageAiGateway
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    /** @return array{enabled: bool, enabled_models: list<string>} */
    public function settings(): array
    {
        $setting = IntegrationSetting::forWorkspace()->where('integration_id', 'ai-gateway')->first();

        return [
            'enabled' => $setting->enabled ?? false,
            'enabled_models' => $setting?->getConfigValue('enabled_models', []) ?? [],
        ];
    }

    /**
     * @param  array{enabled: bool, enabled_models: list<string>}  $validated
     * @return array{enabled: bool, enabled_models: list<string>}
     */
    public function updateSettings(array $validated): array
    {
        $setting = IntegrationSetting::forWorkspace()->where('integration_id', 'ai-gateway')->first();

        if (! $setting) {
            $setting = IntegrationSetting::create([
                'id' => Str::uuid()->toString(),
                'workspace_id' => workspace()->id,
                'integration_id' => 'ai-gateway',
                'enabled' => $validated['enabled'],
                'config' => ['enabled_models' => $validated['enabled_models']],
            ]);
        } else {
            $setting->update([
                'enabled' => $validated['enabled'],
                'config' => array_merge($setting->config ?? [], [
                    'enabled_models' => $validated['enabled_models'],
                ]),
            ]);
        }

        return [
            'enabled' => $setting->enabled,
            'enabled_models' => $setting->getConfigValue('enabled_models', []),
        ];
    }

    /** @return Builder<AiGatewayApiKey> */
    public function keys(bool $includeRevoked): Builder
    {
        return AiGatewayApiKey::forWorkspace()
            ->when(! $includeRevoked, fn ($query) => $query->whereNull('revoked_at'))
            ->orderByDesc('created_at')
            ->orderByDesc('id');
    }

    /**
     * Issue a human-owned key and audit its scopes. The credential is returned
     * only to the issuing caller and never passes through the ledger.
     *
     * @param  array<string, mixed>  $validated
     * @return array{key: AiGatewayApiKey, plainTextKey: string}
     */
    public function issue(User $actor, array $validated): array
    {
        $maxDays = max(1, (int) config('authorization.ai_gateway.max_key_days', 365));
        $expiresAt = isset($validated['expires_at'])
            ? \Illuminate\Support\Carbon::parse($validated['expires_at'])
            : now()->addDays((int) ($validated['expires_in_days'] ?? config('authorization.ai_gateway.default_key_days', 90)));
        if ($expiresAt->greaterThan(now()->addDays($maxDays))) {
            throw ValidationException::withMessages([
                'expires_at' => "API keys can live at most {$maxDays} days.",
            ]);
        }

        $full = AiGatewayApiKey::fullScopes();
        $scopes = [
            'actions' => array_values(array_unique($validated['scopes']['actions'] ?? $full['actions'])),
            'models' => array_values(array_unique($validated['scopes']['models'] ?? $full['models'])),
        ];

        $result = AiGatewayApiKey::generateKey(
            $validated['name'],
            expiresAt: $expiresAt,
            scopes: $scopes,
            createdByUserId: (string) $actor->id,
        );

        // Ledger: identifiers and scopes only; never the plaintext key.
        $this->authorization->recordChange($actor, workspace(), 'ai_gateway.key.create', ['type' => 'ai_gateway_key', 'id' => $result['key']->id], [
            'key_name' => $result['key']->name,
            'key_prefix' => $result['key']->key_prefix,
            'expires_at' => $result['key']->expires_at?->toIso8601String(),
            'scopes' => $scopes,
        ]);

        return $result;
    }

    /** Revoke a visible key, retaining the workspace audit history. */
    public function revoke(User $actor, string $id): void
    {
        $key = AiGatewayApiKey::forWorkspace()->whereNull('revoked_at')->findOrFail($id);
        $key->update(['revoked_at' => now()]);

        $this->authorization->recordChange($actor, workspace(), 'ai_gateway.key.revoke', ['type' => 'ai_gateway_key', 'id' => $key->id], [
            'key_name' => $key->name,
            'key_prefix' => $key->key_prefix,
        ]);
    }
}
