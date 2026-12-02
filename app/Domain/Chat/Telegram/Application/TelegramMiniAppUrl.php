<?php

namespace App\Domain\Chat\Telegram\Application;

use App\Domain\Accounts\Application\SpaLinks;
use App\Models\IntegrationSetting;

/** Keeps bot menus and new Web App buttons on the configured SPA entry. */
final class TelegramMiniAppUrl
{
    /** Preserve custom HTTPS targets and query strings from existing integration settings. */
    public static function forSetting(IntegrationSetting $setting): ?string
    {
        $url = $setting->getConfigValue('mini_app_url');
        if (! config('telegram.mini_app_enabled') || ! is_string($url) || ! str_starts_with($url, 'https://')) {
            return null;
        }

        return preg_replace(
            '~^(https://[^/?#]+)/telegram/mini-app(?=[?#]|$)~',
            '$1'.SpaLinks::path('telegram/mini-app'),
            $url,
        );
    }
}
