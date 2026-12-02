<?php

namespace App\Domain\Chat\Telegram\Application;

use RuntimeException;

/** An expected Mini App refusal that the legacy and v1 APIs render independently. */
class TelegramMiniAppFailure extends RuntimeException
{
    /** @param array{error: string, message?: string, ...} $details */
    public function __construct(public readonly int $status, public readonly array $details)
    {
        parent::__construct($details['message'] ?? $details['error']);
    }
}
