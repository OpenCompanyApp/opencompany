<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\CursorRequest;

/** Filters the tenant's immutable authorization ledger before cursor pagination. */
class LedgerRequest extends CursorRequest
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            ...parent::rules(),
            'kind' => 'sometimes|required|in:decision,security_change',
            'action' => 'sometimes|required|string|max:128',
            'effect' => 'sometimes|required|in:allow,deny,approval_required',
            'actor_id' => 'sometimes|required|string|max:255',
            'resource_type' => 'sometimes|required|string|max:64',
            'resource_id' => 'sometimes|required|string|max:255',
            'correlation_id' => 'sometimes|required|string|max:128',
            'since' => 'sometimes|required|date_format:Y-m-d\TH:i:s\Z,Y-m-d\TH:i:s.v\Z,Y-m-d\TH:i:s.u\Z,Y-m-d\TH:i:sP,Y-m-d\TH:i:s.vP,Y-m-d\TH:i:s.uP',
            'until' => 'sometimes|required|date_format:Y-m-d\TH:i:s\Z,Y-m-d\TH:i:s.v\Z,Y-m-d\TH:i:s.u\Z,Y-m-d\TH:i:sP,Y-m-d\TH:i:s.vP,Y-m-d\TH:i:s.uP',
        ];
    }
}
