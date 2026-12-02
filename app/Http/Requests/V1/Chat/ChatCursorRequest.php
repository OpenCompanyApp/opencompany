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
        return $this->cursor(['id' => self::validId(...), 'created_at' => self::validTimestamp(...)]);
    }
}
