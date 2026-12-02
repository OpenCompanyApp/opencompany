<?php

namespace App\Domain\Files\Application;

use App\Domain\Web\Exceptions\WebProviderException;
use App\Domain\Web\Safety\WebRequestGuard;
use App\Models\WorkspaceDisk;
use Aws\Handler\Guzzle\GuzzleHandler;
use GuzzleHttp\Client;
use GuzzleHttp\Handler\CurlHandler;
use GuzzleHttp\Promise\PromiseInterface;
use GuzzleHttp\Psr7\Uri;
use Illuminate\Contracts\Filesystem\Filesystem;
use Illuminate\Support\Arr;
use Illuminate\Support\Facades\Storage;
use Illuminate\Validation\ValidationException;
use Psr\Http\Message\RequestInterface;
use Psr\Http\Message\ResponseInterface;

/**
 * Builds tenant-controlled storage adapters for settings tests, file operations
 * and the VFS. Only deployment configuration can widen network access.
 */
final class WorkspaceStorage
{
    public function __construct(private readonly WebRequestGuard $guard) {}

    /** Build an adapter whose network connections stay inside storage egress policy. */
    public function build(WorkspaceDisk $disk): Filesystem
    {
        $config = $disk->config ?? [];

        return match ($disk->driver) {
            'local', 'public' => Storage::disk($disk->driver),
            's3' => Storage::build($this->s3($config)),
            'sftp' => Storage::build($this->sftp($config)),
            default => throw $this->invalid(),
        };
    }

    /**
     * Credentials stay explicit so the SDK never falls back to ambient
     * credentials. Ignore transport overrides even on legacy saved rows.
     *
     * @param  array<string, mixed>  $saved
     * @return array<string, mixed>
     */
    private function s3(array $saved): array
    {
        if (! extension_loaded('curl')) {
            throw $this->invalid();
        }

        $config = Arr::only($saved, ['key', 'secret', 'token', 'region', 'bucket', 'endpoint', 'root', 'use_path_style_endpoint']);
        foreach (['key', 'secret', 'region', 'bucket'] as $name) {
            if (! is_string($config[$name] ?? null) || trim($config[$name]) === '' || $config[$name] === '0') {
                throw $this->invalid();
            }
        }

        if (isset($config['endpoint'])) {
            $endpoint = $config['endpoint'];
            if (! is_string($endpoint) || strpbrk($endpoint, "?#\\\\") !== false || preg_match('/[[:cntrl:] ]/', $endpoint)) {
                throw $this->invalid();
            }
            if ($endpoint !== '') {
                $destination = $this->target($endpoint);
                $host = str_contains($destination['host'], ':') ? '['.$destination['host'].']' : $destination['host'];
                $config['endpoint'] = (string) (new Uri($endpoint))->withHost($host);
            } else {
                unset($config['endpoint']);
            }
        }

        // Custom endpoints default to path-style so private compatible servers
        // need only one DNS name. Preserve explicitly configured legacy behavior.
        $config['use_path_style_endpoint'] = (bool) ($config['use_path_style_endpoint'] ?? isset($config['endpoint']));
        $handler = new GuzzleHandler(new Client(['handler' => new CurlHandler]));

        // The SDK may synthesize a bucket host or retry against a regional host.
        // Validate the actual signed request at transport time, on every attempt.
        return $config + [
            'driver' => 's3',
            'http_handler' => function (RequestInterface $request, array $options) use ($handler): PromiseInterface {
                $uri = $request->getUri();
                $target = $this->target((string) $uri);
                $host = strtolower(trim($uri->getHost(), '[]'));
                if ($host !== $target['host']) {
                    throw $this->invalid();
                }

                // Preserve TLS hostname verification and the signed Host header.
                // Bypass environment proxies, redirects and cached connections.
                $curl = [
                    CURLOPT_FRESH_CONNECT => true,
                    CURLOPT_FORBID_REUSE => true,
                ];
                if (! filter_var($host, FILTER_VALIDATE_IP)) {
                    $addresses = array_map(fn (string $ip) => str_contains($ip, ':') ? "[{$ip}]" : $ip, $target['ips']);
                    $curl[CURLOPT_RESOLVE] = [$host.':'.$target['port'].':'.implode(',', $addresses)];
                }

                return $handler($request, array_replace($options, [
                    'allow_redirects' => false,
                    'curl' => $curl,
                    'proxy' => '',
                ]))->then(function (ResponseInterface $response): ResponseInterface {
                    // A redirect is a failed storage operation. In particular,
                    // the SDK must not interpret a redirect as an empty listing.
                    if (intdiv($response->getStatusCode(), 100) === 3) {
                        throw $this->invalid();
                    }

                    return $response;
                });
            },
        ];
    }

    /**
     * Give phpseclib a vetted literal address, so it cannot re-resolve the
     * hostname when it opens or retries the connection.
     *
     * @param  array<string, mixed>  $saved
     * @return array<string, mixed>
     */
    private function sftp(array $saved): array
    {
        $config = Arr::only($saved, ['username', 'password', 'privateKey', 'passphrase', 'root', 'hostFingerprint']);
        $host = $saved['host'] ?? null;
        $port = filter_var($saved['port'] ?? 22, FILTER_VALIDATE_INT, ['options' => ['min_range' => 1, 'max_range' => 65535]]);
        if (! is_string($host) || $port === false || ! is_string($config['username'] ?? null)
            || trim($config['username']) === '' || ! $this->validHost(strtolower(rtrim(trim($host, '[]'), '.')))) {
            throw $this->invalid();
        }

        $key = $config['privateKey'] ?? null;
        // The provider also accepts a server-side filename. Tenants may only supply key contents.
        if ($key !== null && (! is_string($key) || ! preg_match('/^-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----\r?\n/', $key))) {
            throw $this->invalid();
        }

        $host = trim($host, '[]');
        $authority = str_contains($host, ':') ? "[{$host}]" : $host;
        $target = $this->target("http://{$authority}:{$port}");
        $address = $target['ips'][0];

        return $config + [
            'driver' => 'sftp',
            'host' => str_contains($address, ':') ? "[{$address}]" : $address,
            'port' => $port,
        ];
    }

    /** @return array{host: string, port: int, ips: list<string>} */
    private function target(string $url): array
    {
        $parts = parse_url($url);
        $host = strtolower(rtrim(trim((string) ($parts['host'] ?? ''), '[]'), '.'));
        if (! $this->validHost($host) || isset($parts['user']) || isset($parts['pass'])) {
            throw $this->invalid();
        }

        try {
            return $this->guard->assertSafeUrlWithAllowlist($url, config('filesystems.workspace_storage.allowed_private_targets', []));
        } catch (WebProviderException) {
            throw $this->invalid();
        }
    }

    private function validHost(string $host): bool
    {
        // Reject noncanonical IP notations, which DNS and network libraries
        // may interpret differently. DNS names end in a nonnumeric label.
        return filter_var($host, FILTER_VALIDATE_IP) !== false
            || (filter_var($host, FILTER_VALIDATE_DOMAIN, FILTER_FLAG_HOSTNAME) !== false
                && ! preg_match('/(?:^|\.)(?:[0-9]+|0x[0-9a-f]+)$/iD', $host));
    }

    private function invalid(): ValidationException
    {
        return ValidationException::withMessages(['disk' => 'The storage connection settings or destination are not permitted.']);
    }
}
