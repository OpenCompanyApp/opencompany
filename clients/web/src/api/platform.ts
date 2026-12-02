/** Native shells can provide a different origin and read a device token from secure storage. */
export type Platform = {
    apiBaseUrl?: string
} & (
    | { credentials: 'cookie'; readCookies: () => string }
    | { credentials: 'bearer'; getToken: () => Promise<string | null> }
    | { credentials: 'none' }
)

export const browserPlatform: Platform = {
    credentials: 'cookie',
    readCookies: () => document.cookie,
}

export function xsrfToken(cookies: string): string | undefined {
    const raw = cookies.split(';').map(cookie => cookie.trim())
        .find(cookie => cookie.startsWith('XSRF-TOKEN='))?.slice('XSRF-TOKEN='.length)
    if (!raw) return undefined

    try {
        return decodeURIComponent(raw)
    } catch {
        return undefined
    }
}
