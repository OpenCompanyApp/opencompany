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
        // These paths are signed HTTP endpoints. Vue Router would consume the
        // navigation without issuing the request or validating the signature.
        if (!workspace && target && (/^\/(?:email\/verify|verify-email|telegram\/link)\//.test(target)
            || /^\/api\/files\/[^/]+\/download(?:\?|$)/.test(target))) {
            window.location.replace(target)
            return
        }
        await router.replace(workspace ? workspaceLanding(workspace) : target ?? sessionLanding(session))
    }

    async function signedOut() {
        await runtime.api.POST('/auth/logout')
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
