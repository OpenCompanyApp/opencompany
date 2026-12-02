import { expect, test as base, type Request } from '@playwright/test'
import type { components } from '../src/api/schema'

type Realtime = components['schemas']['ClientConfig']['realtime']

/** HTTP and WebSocket protocols identify the same origin for realtime transports. */
function networkOrigin(url: URL) {
    if (url.protocol === 'ws:') return url.origin.replace(/^ws:/, 'http:')
    if (url.protocol === 'wss:') return url.origin.replace(/^wss:/, 'https:')
    if (url.protocol === 'http:' || url.protocol === 'https:') return url.origin
}

function realtimeOrigin(config: Realtime, appOrigin: string) {
    if (config?.driver === 'stream') return networkOrigin(new URL(config.url, appOrigin))
    if (config?.driver === 'reverb') {
        return new URL(`${config.scheme}://${config.host}:${config.port}`).origin
    }
}

export const test = base.extend<{ noEgress: void }>({
    noEgress: [async ({ baseURL, context }, use) => {
        if (!baseURL) throw new Error('The SPA smoke tests require a baseURL.')
        const appOrigin = new URL(baseURL).origin
        // Read the public contract before opening any page, so the first
        // realtime connection is subject to the same allowlist as every retry.
        const configResponse = await context.request.get(new URL('/api/v1/client-config', appOrigin).href, { maxRedirects: 0 })
        expect(configResponse.ok(), 'Could not load client-config for the browser egress guard').toBe(true)
        const config: components['schemas']['ClientConfig'] = await configResponse.json()
        const allowed = new Set([appOrigin, realtimeOrigin(config.realtime, appOrigin)])

        const isExternal = (url: URL) => {
            const origin = networkOrigin(url)
            return origin !== undefined && !allowed.has(origin)
        }
        const blocked = new Set<string>()
        const record = (method: string, url: URL) => blocked.add(`${method} ${url.origin}${url.pathname}`)
        const observe = (request: Request) => {
            const url = new URL(request.url())
            if (isExternal(url)) record(request.method(), url)
        }

        // Context interception applies to every tab, including popups. Also
        // observe requests so redirects and spec-level mocks cannot hide egress.
        context.on('request', observe)
        await context.route(isExternal, async route => {
            const request = route.request()
            record(request.method(), new URL(request.url()))
            await route.abort('blockedbyclient')
        })
        await context.routeWebSocket(isExternal, async socket => {
            record('WebSocket', new URL(socket.url()))
            await socket.close({ code: 1008, reason: 'Unexpected external origin' })
        })
        try {
            await use()
        } finally {
            context.off('request', observe)
            expect([...blocked], 'Unexpected browser egress. Only the app and configured realtime origins are allowed.').toEqual([])
        }
    }, { auto: true }],
})

export { expect }
export type { Page } from '@playwright/test'
