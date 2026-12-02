<?php

namespace App\Domain\Calendar\Application;

use App\Domain\Web\Exceptions\WebProviderException;
use App\Domain\Web\Safety\WebRequestGuard;
use GuzzleHttp\Psr7\FnStream;
use GuzzleHttp\Psr7\Uri;
use GuzzleHttp\Psr7\UriResolver;
use GuzzleHttp\Psr7\Utils;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\Http;
use Illuminate\Validation\ValidationException;
use Psr\Http\Message\ResponseInterface;
use RuntimeException;

/** Bounded, public-only ICS fetching. Never report remote URLs or bodies in errors. */
class FetchCalendarIcs
{
    private const MAX_BYTES = 2 * 1024 * 1024;

    public function __construct(private WebRequestGuard $guard) {}

    /** Validate and pin every connection target before fetching, including redirects. */
    public function fetch(string $url): string
    {
        try {
            for ($hop = 0; $hop <= 3; $hop++) {
                $target = $this->guard->assertSafeUrlWithAllowlist($url);
                if (! extension_loaded('curl')) {
                    break;
                }

                // Use the canonical authority checked by the guard. In
                // particular, a trailing dot must not bypass the cURL pin.
                $uri = new Uri($url);
                $host = str_contains($target['host'], ':') ? '['.$target['host'].']' : $target['host'];
                $url = (string) $uri->withHost($host);
                $curl = [CURLOPT_PROXY => ''];
                if (! filter_var($target['host'], FILTER_VALIDATE_IP)) {
                    $addresses = array_map(fn (string $ip) => str_contains($ip, ':') ? "[{$ip}]" : $ip, $target['ips']);
                    $curl[CURLOPT_RESOLVE] = [$target['host'].':'.$target['port'].':'.implode(',', $addresses)];
                }

                $sink = Utils::streamFor('');
                $bounded = FnStream::decorate($sink, ['write' => function (string $chunk) use ($sink): int {
                    if ($sink->tell() + strlen($chunk) > self::MAX_BYTES) {
                        throw new RuntimeException('Calendar response is too large.');
                    }

                    return $sink->write($chunk);
                }]);
                $response = Http::timeout(5)->withoutRedirecting()->withOptions([
                    'curl' => $curl,
                    'sink' => $bounded,
                    'on_headers' => function (ResponseInterface $response): void {
                        if ((int) $response->getHeaderLine('Content-Length') > self::MAX_BYTES) {
                            throw new RuntimeException('Calendar response is too large.');
                        }
                    },
                ])->get($url);

                if ($response->successful() && strlen($response->body()) <= self::MAX_BYTES) {
                    return $response->body();
                }

                $location = $response->header('Location');
                if (! $response->redirect() || $location === '') {
                    break;
                }
                $url = (string) UriResolver::resolve(new Uri($url), new Uri($location));
            }
        } catch (WebProviderException|ConnectionException|RuntimeException|\InvalidArgumentException) {
            // URLs can carry feed credentials. Return a fixed validation error.
        }

        throw ValidationException::withMessages(['url' => 'Could not fetch a public calendar under 2 MiB from this URL.']);
    }
}
