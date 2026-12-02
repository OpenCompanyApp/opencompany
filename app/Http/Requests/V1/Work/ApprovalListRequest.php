<?php

namespace App\Http\Requests\V1\Work;

/** Approval inbox filters. */
class ApprovalListRequest extends WorkCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'status' => ['sometimes', 'required', 'in:pending,approved,rejected'],
            'search' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
