<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\ClientConfigResource;

/** Publishes configuration needed to boot the API client before sign-in. */
class ClientConfigController
{
    public function __invoke(EmptyRequest $request, HumanAccounts $accounts): ClientConfigResource
    {
        return new ClientConfigResource($accounts);
    }
}
