import createClient from 'openapi-fetch'
import type { paths } from './schema'
import { ApiError } from './errors'
import { browserPlatform, xsrfToken, type Platform } from './platform'

// The wire spec declares CSRF as required in cookie mode. The transport
// supplies it, so callers only provide operation-specific parameters.
type WithTransportHeaders<P> = P extends { header: infer Header }
    ? Omit<P, 'header'> & (keyof Omit<Header, 'X-XSRF-TOKEN'> extends never
        ? { header?: never }
        : { header: Omit<Header, 'X-XSRF-TOKEN'> })
    : P

type WithTransportParameters<Operation> = Operation extends { parameters: infer Parameters }
    ? Omit<Operation, 'parameters'> & { parameters: WithTransportHeaders<Parameters> }
    : Operation

type ClientPaths = {
    [Path in keyof paths]: {
        [Method in keyof paths[Path]]: WithTransportParameters<paths[Path][Method]>
    }
}

interface ClientOptions {
    platform?: Platform
    cache?: RequestCache
    fetch?: (request: Request) => Promise<Response>
    onUnauthorized?: (request: Request) => void
}

const isUnsafe = (method: string) => !['GET', 'HEAD', 'OPTIONS'].includes(method)

/**
 * The client owns credential headers, CSRF bootstrapping and the single CSRF replay.
 * No caller reads a session cookie or needs to know which backend issued one.
 */
export function createApiClient({
    platform = browserPlatform,
    cache,
    fetch: send = globalThis.fetch.bind(globalThis),
    onUnauthorized,
}: ClientOptions = {}) {
    const baseUrl = (platform.apiBaseUrl ?? new URL('/api/v1', window.location.origin).href).replace(/\/$/, '')
    const readToken = () => platform.credentials === 'cookie' ? xsrfToken(platform.readCookies()) : undefined
    let csrfRefresh: Promise<void> | undefined

    const refreshCsrf = () => {
        csrfRefresh ??= send(new Request(`${baseUrl}/auth/csrf`, {
            headers: { Accept: 'application/json' },
            credentials: 'same-origin',
            cache: 'no-store',
        })).then(async response => {
            if (!response.ok) throw await ApiError.from(response)
        }, () => {
            throw new ApiError('Could not reach the server.', 'network_error', 0)
        }).finally(() => { csrfRefresh = undefined })
        return csrfRefresh
    }

    const client = createClient<ClientPaths>({
        baseUrl,
        credentials: platform.credentials === 'cookie' ? 'same-origin' : 'omit',
        cache,
        fetch: async request => {
            const usesCsrf = platform.credentials === 'cookie' && isUnsafe(request.method)
            const replayable = request.headers.has('Idempotency-Key')
            if (!usesCsrf && !replayable) return send(request)

            // Clone before fetch consumes the body. The browser may lose a
            // committed response, so retry keyed requests once with the same
            // serialized body, upload boundary and intent key.
            const retry = request.clone()
            let response: Response
            try {
                response = await send(request)
            } catch (error) {
                if (!replayable || retry.signal.aborted || (error instanceof Error && error.name === 'AbortError')) throw error
                response = await send(retry.clone())
            }
            if (!usesCsrf || response.status !== 419) return response

            await refreshCsrf()
            retry.headers.delete('X-XSRF-TOKEN')
            const token = readToken()
            if (token) retry.headers.set('X-XSRF-TOKEN', token)
            return send(retry)
        },
    })

    client.use({
        async onRequest({ request, schemaPath }) {
            request.headers.set('Accept', 'application/json')
            if (platform.credentials === 'bearer') {
                const token = await platform.getToken()
                if (token) request.headers.set('Authorization', `Bearer ${token}`)
                return request
            }

            if (platform.credentials === 'cookie' && isUnsafe(request.method)) {
                if (!readToken() || schemaPath === '/auth/login') await refreshCsrf()
                const token = readToken()
                if (token) request.headers.set('X-XSRF-TOKEN', token)
            }
            return request
        },
        async onResponse({ request, response }) {
            if (response.status === 401) onUnauthorized?.(request)
            if (!response.ok) throw await ApiError.from(response)
        },
        onError({ error }) {
            if (error instanceof Error && error.name === 'AbortError') return
            return error instanceof ApiError ? error : new ApiError('Could not reach the server.', 'network_error', 0)
        },
    })
    return client
}

/** Call once per mutation intent. The transport preserves this key on retries. */
export function intentHeaders(): { 'Idempotency-Key': string } {
    return { 'Idempotency-Key': crypto.randomUUID() }
}

/** Unwrap a typed successful response that the spec guarantees has a JSON body. */
export function requireData<T>(result: { data?: T }): T {
    if (result.data === undefined) throw new ApiError('The server returned no data.', 'missing_response', 0)
    return result.data
}
