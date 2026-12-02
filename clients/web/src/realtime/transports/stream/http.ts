import { xsrfToken, type Platform } from '@/api/platform'
import { ApiError } from '@/api/errors'

const maxReplayBytes = 2 * 1024 * 1024

/**
 * Same credential strategy as the API client. Native EventSource and WebSocket
 * are cookie-only, so a future bearer opener must use header-capable IO.
 */
export function streamHttp(platform: Extract<Platform, { credentials: 'cookie' }>, apiBase: URL) {
    async function request(url: URL, signal: AbortSignal, body?: string): Promise<Response> {
        const headers = new Headers({ Accept: 'application/json' })
        if (body !== undefined) {
            headers.set('Content-Type', 'application/json')
            const readToken = () => xsrfToken(platform.readCookies())
            if (!readToken()) await refreshCsrf(signal)
            const token = readToken()
            if (token) headers.set('X-XSRF-TOKEN', token)
        }
        const response = await fetch(url, {
            method: body === undefined ? 'GET' : 'POST',
            body, headers, credentials: 'same-origin', signal, cache: 'no-store', redirect: 'error',
        })
        if (!response.ok) throw await ApiError.from(response)
        return response
    }

    async function refreshCsrf(signal: AbortSignal) {
        const url = new URL(apiBase.href)
        url.pathname = `${url.pathname.replace(/\/$/, '')}/auth/csrf`
        const response = await fetch(url, {
            signal, cache: 'no-store', redirect: 'error', credentials: 'same-origin',
            headers: { Accept: 'application/json' },
        })
        if (!response.ok) throw await ApiError.from(response)
    }

    return { request, refreshCsrf }
}

/** Enforce a decoded-body cap before parsing a page with the default 25 entries. */
export async function readReplay(response: Response): Promise<unknown> {
    const reader = response.body?.getReader()
    if (!reader) throw new Error('Missing stream replay body.')
    const decoder = new TextDecoder('utf-8', { fatal: true })
    let bytes = 0
    let text = ''
    try {
        while (true) {
            const { done, value } = await reader.read()
            if (done) return JSON.parse(text + decoder.decode()) as unknown
            bytes += value.byteLength
            if (bytes > maxReplayBytes) throw new Error('Stream replay page exceeds its byte limit.')
            text += decoder.decode(value, { stream: true })
        }
    } finally {
        void reader.cancel().catch(() => {})
    }
}
