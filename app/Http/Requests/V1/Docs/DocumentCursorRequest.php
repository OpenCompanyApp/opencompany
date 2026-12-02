<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\CursorRequest;

/** Document-family IDs are opaque and share the same cursor validation. */
class DocumentCursorRequest extends CursorRequest
{
    /** @param array<string, callable(mixed): bool> $keys Preceding sort keys. */
    public function documentCursor(array $keys = []): ?string
    {
        return $this->cursor($keys + ['id' => fn (mixed $id): bool => is_string($id) && $id !== '' && strlen($id) <= 255]);
    }
}
