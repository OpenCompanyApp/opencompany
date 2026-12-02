<?php

namespace App\Http\Controllers\Api\V1;

use App\Http\Requests\V1\RealtimeAuthRequest;
use App\Http\Resources\V1\RealtimeAuthResource;
use Illuminate\Support\Facades\Broadcast;

/** Authorizes Pusher subscriptions using the same callbacks as the legacy web route. */
class RealtimeAuthController
{
    public function __invoke(RealtimeAuthRequest $request): RealtimeAuthResource
    {
        $payload = Broadcast::auth($request);
        abort_unless(is_array($payload) && isset($payload['auth']), 403);

        return new RealtimeAuthResource($payload);
    }
}
