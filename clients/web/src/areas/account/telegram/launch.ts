type WebApp = {
  initData?: string
  initDataUnsafe?: { start_param?: string }
  themeParams?: Record<string, string>
  colorScheme?: 'light' | 'dark'
  ready?: () => void
  expand?: () => void
}

declare global {
  interface Window {
    Telegram?: { WebApp?: WebApp }
    TelegramWebviewProxy?: { postEvent: (name: string, data: string) => void }
  }
}

function readTheme(raw: string | null): Record<string, string> {
  try {
    const value: unknown = JSON.parse(raw ?? '{}')
    if (!value || typeof value !== 'object') return {}
    return Object.fromEntries(Object.entries(value).filter(
      (entry): entry is [string, string] => typeof entry[1] === 'string' && /^#[\da-f]{6}$/i.test(entry[1]),
    ))
  } catch {
    return {}
  }
}

function isDark(color: string | undefined) {
  if (!color) return window.matchMedia?.('(prefers-color-scheme: dark)').matches ?? false
  const rgb = Number.parseInt(color.slice(1), 16)
  const red = rgb >> 16
  const green = (rgb >> 8) & 255
  const blue = rgb & 255
  return red * 299 + green * 587 + blue * 114 < 128_000
}

function sendToTelegram(name: 'web_app_ready' | 'web_app_expand') {
  if (window.TelegramWebviewProxy) {
    window.TelegramWebviewProxy.postEvent(name, '{}')
  } else if (window.parent !== window) {
    window.parent.postMessage(JSON.stringify({ eventType: name, eventData: {} }), 'https://web.telegram.org')
  }
}

/**
 * Telegram supplies signed launch data in the URL fragment. Keep that value
 * opaque and send it only to the same-origin v1 API. The host can also expose
 * the WebApp object directly. No remote script needs access to our origin.
 *
 * https://core.telegram.org/api/bots/webapps
 */
export function readTelegramLaunch(): WebApp {
  if (window.Telegram?.WebApp?.initData) return window.Telegram.WebApp

  const launch = new URLSearchParams(window.location.hash.slice(1))
  const initData = launch.get('tgWebAppData') ?? ''
  const themeParams = readTheme(launch.get('tgWebAppThemeParams'))
  const start = launch.get('tgWebAppStartParam') ?? new URLSearchParams(initData).get('start_param')

  return {
    initData,
    initDataUnsafe: start ? { start_param: start } : undefined,
    themeParams,
    colorScheme: isDark(themeParams.bg_color) ? 'dark' : 'light',
    ready: () => sendToTelegram('web_app_ready'),
    expand: () => sendToTelegram('web_app_expand'),
  }
}
