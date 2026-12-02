<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Count of unread notifications in the authenticated recipient's workspace inbox. */
class UnreadCountResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['count' => (int) $this->resource];
    }
}
