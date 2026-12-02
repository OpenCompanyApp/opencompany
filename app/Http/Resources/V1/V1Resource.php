<?php

namespace App\Http\Resources\V1;

use DateTimeInterface;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Http\Resources\Json\JsonResource;
use Illuminate\Support\Carbon;

/** Single v1 resources are unwrapped and serialize timestamps in UTC. */
abstract class V1Resource extends JsonResource
{
    public static $wrap = null;

    /** Creation is an operation decision, independent of Eloquent model state. */
    public function withResponse(Request $request, JsonResponse $response): void
    {
        $response->setStatusCode(200);
    }

    protected static function timestamp(?DateTimeInterface $value): ?string
    {
        return $value === null ? null : Carbon::instance($value)->utc()->toISOString();
    }
}
