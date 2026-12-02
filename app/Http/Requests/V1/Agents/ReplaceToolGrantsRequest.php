<?php

namespace App\Http\Requests\V1\Agents;

use App\Http\Requests\V1\V1Request;

/** Replaces the tool override set. An empty set restores defaults. */
class ReplaceToolGrantsRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'grants' => 'present|array|list',
            'grants.*' => 'required|array:scope_key,permission,requires_approval',
            'grants.*.scope_key' => 'required|string|max:255|distinct',
            'grants.*.permission' => 'required|in:allow,deny',
            'grants.*.requires_approval' => 'required|boolean:strict',
        ];
    }
}
