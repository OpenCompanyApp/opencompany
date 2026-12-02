<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use Illuminate\Http\Request;

/** Returns a credential-bearing acceptance link only to its authorized issuer. */
class IssuedInvitationResource extends InvitationResource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [...parent::toArray($request), 'acceptance_url' => $this->resource->acceptanceUrl()];
    }
}
