<?php

namespace App\Http\Requests\V1\Agents;

use App\Http\Requests\V1\V1Request;

/** Replaces the allowlist for a single scope of resource access. */
class ReplaceAccessGrantsRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'keys' => 'present|array|list',
            'keys.*' => 'required|string|max:255|distinct',
        ];
    }
}
