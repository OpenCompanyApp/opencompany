<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\CursorRequest;

/** Validates the shared ordering of work lists before the cursor reaches SQL. */
class WorkCursorRequest extends CursorRequest
{
    public function position(string $timestamp = 'created_at'): ?string
    {
        // Rows use database timestamps. Check the calendar portion as well
        // as the shape so forged cursors cannot cause a failed PostgreSQL cast.
        return $this->cursor([
            $timestamp => static fn ($value) => is_string($value)
                && preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(\.\d{1,6})?$/D', $value)
                && date_parse($value)['error_count'] === 0
                && date_parse($value)['warning_count'] === 0
                && substr($value, 0, 4) !== '0000',
            'id' => static fn ($value) => is_string($value) && $value !== ''
                && strlen($value) <= 512 && ! str_contains($value, "\0"),
        ]);
    }
}
