import { useRoute, useRouter } from 'vue-router'
import { useRuntime } from './runtime'
import { clientConfigKey, sessionKey, sessionQuery } from './queries'
import { safeRedirect, sessionLanding, workspaceLanding } from './guards'
import type { components } from '@/api/schema'

export function useAuthActions() {
    const runtime = useRuntime()
    const router = useRouter()
    const route = useRoute()

    async function signedIn(session: components['schemas']['Me'], workspace?: string) {
        await runtime.queries.cancelQueries({ queryKey: sessionKey })
        runtime.queries.setQueryData(sessionKey, session)
        const target = safeRedirect(route.query.redirect)
        // These handoffs are server endpoints. The browser must issue the HTTP
        // request after sign-in so the server can authorize the action.
        if (!workspace && target && (/^\/(?:email\/verify|verify-email|telegram\/link)\//.test(target)
            || /^\/api\/files\/[^/]+\/download(?:\?|$)/.test(target))) {
            window.location.replace(target)
            return
        }
        await router.replace(workspace ? workspaceLanding(workspace) : target ?? sessionLanding(session))
    }

    async function signedOut() {
        // The answers of running requests are not needed anymore.
        await runtime.queries.cancelQueries()
        try {
            await runtime.api.POST('/auth/logout')
        } catch (error) {
            // Still signed in. Load what was cancelled, so no view waits forever.
            void runtime.queries.invalidateQueries()
            throw error
        }
        runtime.clearSession()
        await router.replace({ name: 'login' })
    }

    async function refreshMemberships() {
        await runtime.queries.invalidateQueries({ queryKey: sessionKey })
        return runtime.queries.fetchQuery(sessionQuery(runtime.api))
    }

    return {
        signedIn,
        signedOut,
        refreshMemberships,
        setupCompleted: () => runtime.queries.invalidateQueries({ queryKey: clientConfigKey }),
    }
}
