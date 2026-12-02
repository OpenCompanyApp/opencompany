<?php

namespace App\Http\Requests\V1\Account;

use App\Http\Requests\V1\V1Request;

/** Accepts the signed WebView launch only in the POST body. */
class TelegramLaunchRequest extends V1Request
{
    /** Telegram init data is opaque and must reach the verifier without coercion. */
    public const INIT_DATA_RULES = ['required', 'string', 'max:16384'];

    public function rules(): array
    {
        return ['init_data' => self::INIT_DATA_RULES];
    }
}
