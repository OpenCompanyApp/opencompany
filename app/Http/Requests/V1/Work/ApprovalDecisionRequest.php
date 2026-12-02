<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** The caller decides the scope recorded on the approval as a whole. */
class ApprovalDecisionRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'decision' => ['required', 'in:approved,rejected'],
            'scope' => ['prohibited'],
        ];
    }
}
