<?php

namespace App\Domain\Integrations\Application;

use App\Domain\Ai\Codex\CodexOAuthService;
use App\Domain\Ai\Codex\CodexTokenStore;
use App\Models\IntegrationSetting;
use App\Models\User;
use Illuminate\Http\Client\Response;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Crypt;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Str;
use RuntimeException;

/**
 * Manages the installation Codex account. Device attempts are bound to their
 * issuer and carry an opaque ID so provider credentials stay on the backend.
 */
class ManageCodexConnection
{
    public function __construct(private readonly CodexOAuthService $oauth) {}

    /** @return array{id: string, user_code: string, verification_url: string, poll_interval_seconds: int} */
    public function start(User $actor): array
    {
        $device = $this->oauth->initiateDeviceAuth();
        $id = (string) Str::uuid();
        $interval = max(1, (int) $device['interval'] + 3);

        Cache::put(
            $this->key($actor, $id),
            Crypt::encryptString(json_encode($device, JSON_THROW_ON_ERROR)),
            now()->addMinutes(15),
        );

        return [
            'id' => $id,
            'user_code' => $device['user_code'],
            'verification_url' => CodexOAuthService::ISSUER.'/codex/device',
            'poll_interval_seconds' => $interval,
        ];
    }

    /**
     * Check an actor-bound attempt. The lock prevents concurrent requests from
     * exchanging the same one-time provider code twice.
     */
    public function poll(User $actor, string $attempt): bool
    {
        $key = $this->key($actor, $attempt);

        return Cache::lock($key.':poll', 90)->block(2, function () use ($key): bool {
            $data = Cache::get($key);
            abort_unless(is_string($data), 404);
            $device = json_decode(Crypt::decryptString($data), true, flags: JSON_THROW_ON_ERROR);
            $tokens = $this->oauth->pollDeviceAuth($device['device_auth_id'], $device['user_code']);
            if ($tokens === null) {
                return false;
            }

            $this->oauth->storeTokens($tokens);
            Cache::forget($key);

            return true;
        });
    }

    public function disconnect(): void
    {
        CodexTokenStore::clear();
    }

    /** Sends a minimal inference to verify the existing installation credential. */
    public function probe(): Response
    {
        $token = $this->oauth->getAccessToken();
        if (! $token) {
            throw new RuntimeException('Not authenticated. Please log in first.');
        }

        return Http::withToken($token)
            ->withHeaders(array_filter(['ChatGPT-Account-Id' => $this->oauth->getAccountId()]))
            ->timeout(30)
            ->post(rtrim(config('codex.url'), '/').'/responses', [
                'model' => $this->probeModel(),
                'input' => 'Say "Connection successful" in exactly those two words.',
                'max_output_tokens' => 20,
            ]);
    }

    public function probeModel(): string
    {
        $model = array_key_first(IntegrationSetting::getAvailableIntegrations()['codex']['models'] ?? []);
        if (! is_string($model)) {
            throw new RuntimeException('No Codex models are configured.');
        }

        return $model;
    }

    private function key(User $actor, string $id): string
    {
        return 'v1:codex:device:'.$actor->id.':'.$id;
    }
}
