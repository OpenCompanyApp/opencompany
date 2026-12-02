<?php

namespace App\Http\Requests\V1\Integrations;

use App\Domain\Authorization\Engine\PolicyEngine;
use App\Http\Requests\V1\V1Request;
use Illuminate\Validation\Rule;

/** Validates explicit key restrictions; omitted scopes use gateway defaults. */
class IssueGatewayKeyRequest extends V1Request
{
    public function rules(): array
    {
        $maxDays = max(1, (int) config('authorization.ai_gateway.max_key_days', 365));

        return [
            'name' => ['required', 'string', 'max:255'],
            'expires_in_days' => ['sometimes', 'required', 'integer', 'min:1', "max:{$maxDays}", 'prohibits:expires_at'],
            'expires_at' => ['sometimes', 'required', 'date', 'after:now'],
            'scopes' => ['sometimes', 'required', 'array:actions,models'],
            'scopes.actions' => ['sometimes', 'required', 'array', 'list', 'min:1'],
            'scopes.actions.*' => ['required', 'string', Rule::in(PolicyEngine::GATEWAY_OPERATIONS)],
            'scopes.models' => ['sometimes', 'required', 'array', 'list', 'min:1'],
            'scopes.models.*' => ['required', 'string', 'max:255'],
        ];
    }
}
