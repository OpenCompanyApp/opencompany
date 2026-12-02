<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\CursorRequest;

/** Cursor ordering keys shared by chat lists. They match stored opaque IDs and timestamps. */
class ChatCursorRequest extends CursorRequest
{
    public function byId(): ?string
    {
        return $this->cursor(['id' => self::validId(...)]);
    }

    public function byCreatedAt(): ?string
    {
        return $this->cursor(['id' => self::validId(...), 'created_at' => self::validTime(...)]);
    }

    private static function validId(mixed $id): bool
    {
        return is_string($id) && $id !== '' && strlen($id) <= 255 && ! str_contains($id, "\0");
    }

    private static function validTime(mixed $value): bool
    {
        if (! is_string($value) || ! preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value)) {
            return false;
        }

        $time = \DateTimeImmutable::createFromFormat('!Y-m-d H:i:s', $value);

        return $time !== false && $time->format('Y-m-d H:i:s') === $value && ! str_starts_with($value, '0000-');
    }
}
