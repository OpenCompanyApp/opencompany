<?php

namespace App\Http\Requests\V1\Account;

/** Detail panels can select an item or a literal short ID from Telegram deep links. */
class TelegramPanelRequest extends TelegramLaunchRequest
{
    public function rules(): array
    {
        return parent::rules() + ['target_id' => ['sometimes', 'required', 'string', 'max:255', 'not_regex:/\x00/']];
    }
}
