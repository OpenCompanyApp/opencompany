<?php

namespace App\Http\Requests\V1;

/** Declares a v1 operation that consumes no request fields. */
class EmptyRequest extends V1Request
{
    public function rules(): array
    {
        return [];
    }
}
