<?php

namespace App\Http\Requests\V1\Account;

use App\Http\Requests\V1\CursorRequest;

/** Validates only query fields and the inbox's chronological cursor. */
class NotificationListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['unread_only' => ['sometimes', 'required', 'in:true,false']];
    }

    public function inboxCursor(): ?string
    {
        return $this->cursor(['id' => self::validId(...), 'inbox_at' => self::validTimestamp(...)]);
    }
}
