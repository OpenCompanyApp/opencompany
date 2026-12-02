<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** Fields for a human-authored step. Runtime checkpoints own tool metadata. */
class StepWriteRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'description' => [$this->isMethod('POST') ? 'required' : 'sometimes', 'required', 'string'],
            'step_type' => ['sometimes', 'required', 'in:action,decision,approval,sub_task,message'],
        ];
    }
}
