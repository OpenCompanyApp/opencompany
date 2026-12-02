<?php

namespace App\Http\Resources\V1;

use Illuminate\Http\Request;

/** Public projection shared by live console outcomes and persisted Work traces. */
final class CodeDiagnosticResource extends V1Resource
{
    /**
     * Normalize legacy error keys and fill missing fields.
     *
     * @return array<string, mixed>
     */
    public function toArray(Request $request): array
    {
        return self::fields($this->resource);
    }

    /**
     * @param array<string, mixed> $error
     * @return array<string, mixed>
     */
    public static function fields(array $error): array
    {
        $effect = $error['effect_status'] ?? $error['effectStatus'] ?? null;

        return [
            'type' => is_string($error['type'] ?? null) ? $error['type'] : 'runtime_error',
            'message' => is_string($error['message'] ?? null) ? $error['message'] : 'Code execution failed.',
            'line' => self::position($error['line'] ?? null),
            'column' => self::position($error['column'] ?? null),
            'suggestion' => is_string($error['suggestion'] ?? null) ? $error['suggestion'] : null,
            'retryable' => ($error['retryable'] ?? false) === true,
            'effect_status' => in_array($effect, ['none', 'pending', 'denied', 'unknown', 'succeeded'], true) ? $effect : 'none',
        ];
    }

    private static function position(mixed $value): ?int
    {
        return is_int($value) && $value >= 0 ? $value : null;
    }
}
