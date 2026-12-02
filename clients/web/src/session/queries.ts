import { queryOptions } from '@tanstack/vue-query'
import type { createApiClient } from '@/api/client'
import { requireData } from '@/api/client'
import { ApiError } from '@/api/errors'

export const sessionKey = ['session', 'me'] as const
export const clientConfigKey = ['client-config'] as const
export const workspaceKey = (id: string) => ['workspace', id] as const

export function sessionQuery(api: ReturnType<typeof createApiClient>) {
    return queryOptions({
        queryKey: sessionKey,
        queryFn: async ({ signal }) => {
            try {
                return requireData(await api.GET('/me', { signal }))
            } catch (error) {
                if (error instanceof ApiError && error.status === 401) return null
                throw error
            }
        },
        staleTime: 30_000,
        retry: false,
    })
}

export function configQuery(api: ReturnType<typeof createApiClient>) {
    return queryOptions({
        queryKey: clientConfigKey,
        queryFn: async ({ signal }) => requireData(await api.GET('/client-config', { signal })),
        staleTime: Infinity,
    })
}
