<?php

namespace App\Http\Requests\V1\Work;

/** Approval inbox filters. */
class ApprovalListRequest extends WorkCursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'status' => ['sometimes', 'required', 'in:pending,partially_approved,approved,rejected,expired'],
            'type' => ['sometimes', 'required', 'in:action,budget,spawn,access,purge,trash'],
            'search' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }
}
