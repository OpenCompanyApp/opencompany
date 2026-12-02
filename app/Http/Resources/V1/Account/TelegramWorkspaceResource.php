<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** A workspace accessible to the signed Telegram launch. */
class TelegramWorkspaceResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->resource['id'],
            'name' => $this->resource['name'],
            'slug' => $this->resource['slug'],
            'role' => $this->resource['role'],
            'bot_username' => $this->resource['bot_username'],
        ];
    }
}
