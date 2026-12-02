<?php

namespace App\Http\Requests\V1\RoutinesDev;

use App\Http\Requests\V1\V1Request;

/** A bounded, unique list. The use case resolves the full set before side effects. */
final class BulkRoutineInput extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'routine_ids' => ['required', 'array', 'list', 'min:1', 'max:100'],
            'routine_ids.*' => ['required', 'string', 'max:255', 'distinct'],
        ];
    }
}
