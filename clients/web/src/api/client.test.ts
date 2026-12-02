import { describe, expect, it, vi } from 'vitest'
import { createApiClient, intentHeaders } from './client'
import { ApiError } from './errors'

const base = 'https://test.example/api/v1'
const empty = (status: number) => new Response(null, { status })

describe('API transport', () => {
    it('sets cookie credentials and retries the original body once after a 419', async () => {
        let jar = ''
        const sent: { token: string | null; body: string }[] = []
        const fetch = vi.fn(async (request: Request) => {
            expect(request.credentials).toBe('same-origin')
            expect(request.headers.get('Accept')).toBe('application/json')
            if (request.url.endsWith('/csrf')) {
                jar = jar ? 'XSRF-TOKEN=fresh%3D' : 'XSRF-TOKEN=stale'
                return empty(204)
            }
            sent.push({ token: request.headers.get('X-XSRF-TOKEN'), body: await request.text() })
            return empty(sent.length === 1 ? 419 : 204)
        })
        const api = createApiClient({ fetch, platform: { apiBaseUrl: base, credentials: 'cookie', readCookies: () => jar } })
        const body = { email: 'owner@example.test' }
        await api.POST('/auth/password/forgot', { body, parseAs: 'text' })
        expect(sent).toEqual([
            { token: 'stale', body: JSON.stringify(body) },
            { token: 'fresh=', body: JSON.stringify(body) },
        ])
        expect(fetch).toHaveBeenCalledTimes(4)
    })

    it('replays a lost mutation response with the serialized body and original intent key', async () => {
        const sent: { key: string | null; body: string }[] = []
        const fetch = vi.fn(async (request: Request) => {
            sent.push({ key: request.headers.get('Idempotency-Key'), body: await request.text() })
            if (sent.length === 1) throw new TypeError('Response was lost')
            return Response.json({ id: 'one-channel' }, { status: 201 })
        })
        const api = createApiClient({
            fetch,
            platform: { apiBaseUrl: base, credentials: 'bearer', getToken: async () => 'fixture' },
        })
        const body = { name: 'Planning' }
        const path = { workspace: 'workspace' }
        const header = intentHeaders()

        await api.POST('/workspaces/{workspace}/channels', { params: { path, header }, body })
        await api.POST('/workspaces/{workspace}/channels', { params: { path, header: intentHeaders() }, body })

        expect(sent).toHaveLength(3)
        expect(sent[1]).toEqual(sent[0])
        expect(sent[0]).toEqual({ key: header['Idempotency-Key'], body: JSON.stringify(body) })
        expect(sent[2]?.key).not.toBe(sent[0]?.key)
    })

    it('returns the second CSRF failure without replaying again', async () => {
        const fetch = vi.fn(async (request: Request) => empty(request.url.endsWith('/csrf') ? 204 : 419))
        const api = createApiClient({ fetch, platform: { apiBaseUrl: base, credentials: 'cookie', readCookies: () => 'XSRF-TOKEN=stale' } })
        await expect(api.POST('/auth/logout')).rejects.toMatchObject({ status: 419 })
        expect(fetch).toHaveBeenCalledTimes(3)
    })

    it('requests a fresh cookie before login even with a pre-existing token', async () => {
        let cookie = 'XSRF-TOKEN=old'
        const fetch = vi.fn(async (request: Request) => {
            if (request.url.endsWith('/csrf')) {
                cookie = 'XSRF-TOKEN=new'
                return empty(204)
            }
            expect(request.headers.get('X-XSRF-TOKEN')).toBe('new')
            return empty(204)
        })
        const api = createApiClient({ fetch, platform: { apiBaseUrl: base, credentials: 'cookie', readCookies: () => cookie } })
        await api.POST('/auth/login', { body: { email: 'owner@example.test', password: 'example', remember: false } })
        expect(fetch).toHaveBeenCalledTimes(2)
    })

    it('takes the bearer token from the platform and omits cookies and CSRF', async () => {
        const fetch = vi.fn(async (request: Request) => {
            expect(request.credentials).toBe('omit')
            expect(request.headers.get('Authorization')).toBe('Bearer device-token')
            expect(request.headers.has('X-XSRF-TOKEN')).toBe(false)
            return empty(204)
        })
        const api = createApiClient({ fetch, platform: { apiBaseUrl: base, credentials: 'bearer', getToken: async () => 'device-token' } })
        await api.POST('/auth/logout')
        expect(fetch).toHaveBeenCalledTimes(1)
    })

    it('maps structured and non-JSON errors and notifies the session on 401', async () => {
        const unauthorized = vi.fn()
        const fetch = vi.fn<typeof globalThis.fetch>()
            .mockResolvedValueOnce(Response.json({ code: 'validation_failed', message: 'Invalid', errors: { email: ['Required'] }, trace_ref: 'trace' }, { status: 422 }))
            .mockResolvedValueOnce(new Response('Unauthorized', { status: 401 }))
        const api = createApiClient({ fetch, onUnauthorized: unauthorized, platform: { apiBaseUrl: base, credentials: 'cookie', readCookies: () => 'XSRF-TOKEN=x' } })
        await expect(api.POST('/auth/password/reset', { body: { email: '', token: '', password: '', password_confirmation: '' } }))
            .rejects.toMatchObject({ code: 'validation_failed', message: 'Invalid', status: 422, errors: { email: ['Required'] }, traceRef: 'trace' })
        await expect(api.GET('/me')).rejects.toMatchObject({ code: 'http_401', status: 401 })
        expect(unauthorized).toHaveBeenCalledTimes(1)
        expect(await ApiError.from(new Response('Gateway error', { status: 502 }))).toBeInstanceOf(ApiError)
    })
})
