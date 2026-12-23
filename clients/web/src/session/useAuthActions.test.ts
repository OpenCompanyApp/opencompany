import { useQuery, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { createRuntime, RuntimeKey } from './runtime'
import { useAuthActions } from './useAuthActions'

/** Mount a view whose list never answers, and sign out with `answer`. */
async function open(answer: () => Response) {
    const runtime = createRuntime()
    const requests: string[] = []
    const signals: AbortSignal[] = []
    runtime.api = createApiClient({ fetch: vi.fn(async (request: Request) => {
        requests.push(new URL(request.url).pathname)
        return answer()
    }) })
    let actions!: ReturnType<typeof useAuthActions>
    const page = { template: '<div />' }
    const router = createRouter({
        history: createMemoryHistory(),
        routes: [{ path: '/', component: page }, { path: '/login', name: 'login', component: page }],
    })
    await router.push('/')
    mount({
        setup() {
            actions = useAuthActions()
            useQuery({
                queryKey: ['workspace', 'one', 'agents'],
                queryFn: ({ signal }) => {
                    signals.push(signal)
                    return new Promise(() => {})
                },
            })
            return () => null
        },
    }, {
        global: {
            plugins: [router, [VueQueryPlugin, { queryClient: runtime.queries }]],
            provide: { [RuntimeKey as symbol]: runtime },
        },
    })
    await flushPromises()
    return { actions, requests, signals, router }
}

it('cancels running requests before it signs out', async () => {
    const view = await open(() => {
        // The list is already cancelled when the sign-out arrives.
        expect(view.signals.map(signal => signal.aborted)).toEqual([true])
        return new Response(null, { status: 204 })
    })
    await view.actions.signedOut()

    expect(view.requests.at(-1)).toBe('/api/v1/auth/logout')
    expect(view.router.currentRoute.value.name).toBe('login')
    expect(view.signals).toHaveLength(1)
})

it('loads the cancelled data again when the sign-out fails', async () => {
    const view = await open(() => Response.json({ code: 'server_error', message: 'Try again.' }, { status: 500 }))
    await expect(view.actions.signedOut()).rejects.toThrow('Try again.')
    await flushPromises()

    expect(view.signals.map(signal => signal.aborted)).toEqual([true, false])
    expect(view.router.currentRoute.value.path).toBe('/')
})
