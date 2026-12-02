<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\TelegramUpdateReceipt;
use Illuminate\Http\Request;

/** Summarizes a persisted update receipt without its Telegram body. */
class TelegramReceiptResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var TelegramUpdateReceipt $receipt */
        $receipt = $this->resource;

        return [
            'id' => (string) $receipt->id,
            'update_id' => (string) $receipt->update_id,
            'update_type' => $receipt->update_type,
            'status' => $receipt->status,
            'retry_count' => (int) $receipt->retry_count,
            'received_at' => self::timestamp($receipt->getAttribute('received_at')),
            'processed_at' => self::timestamp($receipt->getAttribute('processed_at')),
        ];
    }
}
