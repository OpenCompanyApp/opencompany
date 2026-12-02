<?php

namespace App\Http\Resources\V1;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Domain\Accounts\Application\SpaLinks;
use Illuminate\Http\Request;

/** Client boot settings. Only the public Reverb key is exposed. */
class ClientConfigResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var HumanAccounts $accounts */
        $accounts = $this->resource;
        $key = config('broadcasting.connections.reverb.key');
        // Keep the published browser endpoint distinct from the server-side
        // broadcast driver, which connects to Reverb on the local network.
        $reverb = config('reverb.apps.apps.0.options', []);
        $reverbHost = $reverb['host'] ?? null;

        return [
            'app_name' => (string) config('app.name'),
            'version' => (string) config('app.version'),
            'spa_base_path' => SpaLinks::basePath(),
            'auth' => [
                'setup_required' => $accounts->setupRequired(),
                'registration_open' => $accounts->registrationOpen(),
                'password_reset_enabled' => true,
                'email_verification_required' => true,
            ],
            'realtime' => config('broadcasting.default') === 'reverb' && $key ? [
                'driver' => 'reverb',
                'key' => (string) $key,
                'host' => $reverbHost ?: $request->getHost(),
                'port' => $reverbHost ? (int) $reverb['port'] : $request->getPort(),
                'scheme' => $reverbHost ? $reverb['scheme'] : $request->getScheme(),
                'auth_endpoint' => route('api.v1.realtime.auth', absolute: false),
            ] : null,
            'uploads' => ['max_file_size_bytes' => (int) config('api_v1.max_file_size_bytes')],
        ];
    }
}
