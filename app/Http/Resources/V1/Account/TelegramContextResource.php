<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Signed launch context and the panels the linked actor is authorized to open. */
class TelegramContextResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'workspace' => $this->resource['workspace'],
            'user' => $this->resource['user'],
            'telegram' => $this->resource['telegram'],
            'panels' => $this->resource['panels'],
        ];
    }
}
