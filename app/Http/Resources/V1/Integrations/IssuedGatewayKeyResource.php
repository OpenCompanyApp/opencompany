<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Issuance is the one response that can carry the newly minted credential. */
class IssuedGatewayKeyResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            ...GatewayKeyResource::make($this->resource['key'])->resolve($request),
            'key' => $this->resource['plainTextKey'],
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        $response->setStatusCode(201)->headers->set('Cache-Control', 'no-store');
    }
}
