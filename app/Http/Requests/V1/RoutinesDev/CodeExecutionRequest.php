<?php

namespace App\Http\Requests\V1\RoutinesDev;

use App\Http\Requests\V1\V1Request;

/** Console accepts source and mode only. Callers cannot select tools or a sandbox profile. */
final class CodeExecutionRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'code' => ['required', 'string', 'max:524288'],
            'mode' => ['sometimes', 'required', 'string', 'in:validate,execute'],
        ];
    }
}
