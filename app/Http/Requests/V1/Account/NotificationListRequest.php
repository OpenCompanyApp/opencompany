<?php

namespace App\Http\Requests\V1\Account;

use App\Http\Requests\V1\CursorRequest;
use DateTimeImmutable;

/** Validates only query fields and the inbox's chronological cursor. */
class NotificationListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['unread_only' => ['sometimes', 'required', 'in:true,false']];
    }

    public function inboxCursor(): ?string
    {
        return $this->cursor([
            'id' => fn (mixed $id): bool => is_string($id) && $id !== '' && strlen($id) <= 255 && ! str_contains($id, "\0"),
            'inbox_at' => function (mixed $date): bool {
                if (! is_string($date) || ! preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $date)) {
                    return false;
                }

                $timestamp = DateTimeImmutable::createFromFormat('!Y-m-d H:i:s', $date);

                return $timestamp !== false && $timestamp->format('Y-m-d H:i:s') === $date && ! str_starts_with($date, '0000');
            },
        ]);
    }
}
