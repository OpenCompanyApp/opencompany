<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Only the challenge's user-facing activation details leave the backend. */
class CodexAttemptResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => $this->resource['id'],
            'user_code' => $this->resource['user_code'],
            'verification_url' => $this->resource['verification_url'],
            'poll_interval_seconds' => $this->resource['poll_interval_seconds'],
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        $response->setStatusCode(201)->headers->set('Cache-Control', 'no-store');
    }
}
