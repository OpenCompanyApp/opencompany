<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** The newly recorded diagnostic delivery and the test target's display label. */
class TelegramTestDeliveryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'target' => $this->resource['target'],
            'delivery' => new TelegramDeliveryResource($this->resource['delivery']),
        ];
    }

    public function withResponse(Request $request, JsonResponse $response): void
    {
        $response->setStatusCode(201);
    }
}
