<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\CursorRequest;

/** Validates the shared ordering of work lists before the cursor reaches SQL. */
class WorkCursorRequest extends CursorRequest
{
    public function position(string $timestamp = 'created_at'): ?string
    {
        return $this->cursor([
            $timestamp => fn (mixed $value) => self::validTimestamp($value, allowFraction: true),
            'id' => static fn ($value) => is_string($value) && $value !== ''
                && strlen($value) <= 512 && ! str_contains($value, "\0"),
        ]);
    }
}
