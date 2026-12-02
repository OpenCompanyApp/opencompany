<?php

namespace App\Http\Requests\V1;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Api\V1\ApiProblem;

/** Rejects completed setup before validating private registration fields. */
class SetupRequest extends RegisterRequest
{
    public function authorize(HumanAccounts $accounts): bool
    {
        if (! $accounts->setupRequired() || $this->user('sanctum') !== null) {
            throw new ApiProblem(403, 'setup_complete', 'Setup has already been completed.');
        }

        return true;
    }

    public function rules(): array
    {
        return [...parent::rules(), 'workspace_name' => ['required', 'string', 'max:255']];
    }
}
