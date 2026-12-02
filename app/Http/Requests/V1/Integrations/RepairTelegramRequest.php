<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Selects approved operations on durable Telegram state. */
class RepairTelegramRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'actions' => ['sometimes', 'required', 'array', 'list', 'min:1', 'max:3'],
            'actions.*' => ['required', 'distinct', 'in:expire_interactions,repair_conversations,repair_webhook'],
        ];
    }
}
