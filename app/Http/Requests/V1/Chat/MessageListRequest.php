<?php

namespace App\Http\Requests\V1\Chat;

/** Keyset and optional message anchors for one readable channel. */
class MessageListRequest extends ChatCursorRequest
{
    /** Message history orders legacy and current rows by their effective timestamp. */
    public function byCreatedAt(): ?string
    {
        return $this->cursor(['id' => self::validId(...), 'message_at' => self::validTimestamp(...)]);
    }

    public function rules(): array
    {
        return parent::rules() + [
            'before' => ['sometimes', 'required', 'string', 'max:255', 'prohibits:after'],
            'after' => ['sometimes', 'required', 'string', 'max:255'],
            'reply_to_id' => ['sometimes', 'required', 'string', 'max:255'],
            'pinned' => ['sometimes', 'required', 'in:true,false'],
        ];
    }
}
