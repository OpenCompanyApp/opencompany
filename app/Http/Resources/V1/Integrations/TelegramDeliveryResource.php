<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use App\Models\TelegramDelivery;
use Illuminate\Http\Request;

/** Summarizes an observed delivery without message text or provider bodies. */
class TelegramDeliveryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var TelegramDelivery $delivery */
        $delivery = $this->resource;

        return [
            'id' => (string) $delivery->id,
            'chat_id' => (string) $delivery->chat_id,
            'telegram_message_id' => $delivery->telegram_message_id === null ? null : (string) $delivery->telegram_message_id,
            'method' => $delivery->getAttribute('request_payload')['method'] ?? null,
            'status' => $delivery->status,
            'attempts' => (int) $delivery->attempts,
            'created_at' => self::timestamp($delivery->created_at),
            'sent_at' => self::timestamp($delivery->getAttribute('sent_at')),
        ];
    }
}
