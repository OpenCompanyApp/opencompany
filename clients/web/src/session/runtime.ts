import { inject, type InjectionKey } from 'vue'
import { QueryClient, useQuery } from '@tanstack/vue-query'
import type { Router } from 'vue-router'
import { createApiClient } from '@/api/client'
import { isUnavailableResource } from '@/api/errors'
import { interrupt } from './guards'
import { configQuery, sessionKey, sessionQuery } from './queries'

export function createRuntime() {
    const queries = new QueryClient({
        defaultOptions: {
            queries: {
                // Missing and denied objects should surface immediately. Keep
                // the default retry budget for transient failures.
                retry: (failureCount, error) => !isUnavailableResource(error) && failureCount < 3,
            },
        },
    })
    let router: Router | undefined

    function clearSession() {
        // Retire all private data, including in-flight queries, before another
        // account can authenticate in the same browser tab.
        queries.removeQueries({ predicate: query => query.queryKey[0] !== 'client-config' })
        queries.setQueryData(sessionKey, null)
    }

    const api = createApiClient({
        onUnauthorized(request) {
            if (request.signal.aborted) return
            const route = router?.currentRoute.value
            const hadSession = !!queries.getQueryData(sessionKey)
            // Initial /me is also the anonymous-session probe on public pages.
            if (!hadSession && !route?.meta.auth) return
            clearSession()
            if (route?.meta.auth) {
                void router?.replace(interrupt('login', route))
            }
        },
    })

    return {
        api,
        queries,
        clearSession,
        bindRouter(value: Router) { router = value },
    }
}

export const RuntimeKey: InjectionKey<ReturnType<typeof createRuntime>> = Symbol('runtime')

export function useRuntime() {
    const runtime = inject(RuntimeKey)
    if (!runtime) throw new Error('The SPA runtime was not provided.')
    return runtime
}

export function useSession() {
    return useQuery(sessionQuery(useRuntime().api))
}

export function useClientConfig() {
    return useQuery(configQuery(useRuntime().api))
}
