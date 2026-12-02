<?php

namespace App\Http\Requests\V1;

use Illuminate\Pagination\Cursor;
use Illuminate\Validation\ValidationException;

/** Common cursor query parameters. Each list must check its own ordering keys. */
class CursorRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'cursor' => ['sometimes', 'required', 'string', 'max:2048', 'regex:/^[a-zA-Z0-9_-]+$/D'],
            'limit' => ['sometimes', 'required', 'integer', 'min:1', 'max:100'],
        ];
    }

    /** @return array<string, mixed> */
    public function validationData(): array
    {
        return $this->query();
    }

    public function limit(): int
    {
        return (int) $this->validated('limit', 25);
    }

    /**
     * Decode the transport cursor only after checking the direction and each
     * ordering value. A malformed cursor is a 422 before it can reach SQL.
     *
     * @param  array<string, callable(mixed): bool>  $keys
     */
    public function cursor(array $keys): ?string
    {
        $encoded = $this->validated('cursor');
        if ($encoded === null) {
            return null;
        }

        $decoded = base64_decode(strtr($encoded, '-_', '+/'), strict: true);
        $parameters = $decoded === false ? null : json_decode($decoded, true);
        if (! is_array($parameters) || ! is_bool($parameters['_pointsToNextItems'] ?? null)) {
            throw ValidationException::withMessages(['cursor' => 'The cursor is invalid.']);
        }

        foreach ($keys as $key => $valid) {
            if (! $valid($parameters[$key] ?? null)) {
                throw ValidationException::withMessages(['cursor' => 'The cursor is invalid for this list.']);
            }
        }

        return (new Cursor(array_intersect_key($parameters, $keys), $parameters['_pointsToNextItems']))->encode();
    }
}
