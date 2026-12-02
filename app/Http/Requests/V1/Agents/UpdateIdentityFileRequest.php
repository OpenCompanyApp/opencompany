<?php

namespace App\Http\Requests\V1\Agents;

use App\Http\Requests\V1\V1Request;

/** Validates the replacement text for a known agent prompt document. */
class UpdateIdentityFileRequest extends V1Request
{
    public function rules(): array
    {
        return ['content' => 'required|string'];
    }
}
