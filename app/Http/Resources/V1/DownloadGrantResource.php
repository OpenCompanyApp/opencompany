<?php

namespace App\Http\Resources\V1;

use App\Models\User;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\URL;

/** Short-lived download capability issued only after the caller has authorized the exact resource. */
final class DownloadGrantResource extends V1Resource
{
    /**
     * Bind the issuer and target to the signature so redemption can recheck current access.
     *
     * @param array<string, string> $parameters
     */
    public static function issue(string $route, User $issuer, array $parameters): JsonResponse
    {
        $expires = now()->addMinutes(5)->startOfSecond();

        return (new self([
            'url' => URL::temporarySignedRoute($route, $expires, [...$parameters, 'actor' => (string) $issuer->id]),
            'expires_at' => $expires,
        ]))->response();
    }

    /** @return array{url: string, expires_at: string|null} */
    public function toArray(Request $request): array
    {
        return [
            'url' => $this->resource['url'],
            'expires_at' => self::timestamp($this->resource['expires_at']),
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        parent::withResponse($request, $response);
        $response->header('Cache-Control', 'private, no-store');
    }
}
