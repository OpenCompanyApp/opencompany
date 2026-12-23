import type { RouteLocationResolved, RouteLocationRaw } from 'vue-router'
import type { components } from '@/api/schema'

declare module 'vue-router' {
    interface RouteMeta {
        auth?: boolean
        guest?: boolean
        workspace?: boolean
        title?: string
    }
}

type Me = components['schemas']['Me']
type Config = components['schemas']['ClientConfig']

export function workspaceLanding(slug: string): RouteLocationRaw {
    return { name: 'chat', params: { ws: slug } }
}

export function sessionLanding(me: Me): RouteLocationRaw {
    const workspace = me.memberships[0]?.workspace
    return workspace ? workspaceLanding(workspace.slug) : { name: 'create-workspace' }
}

/** Accept only router-local paths when resuming an interrupted visit. */
export function safeRedirect(redirect: unknown): string | undefined {
    return typeof redirect === 'string' && /^\/(?![/\\])/.test(redirect) && !/[\\\u0000-\u0020]/.test(redirect)
        ? redirect : undefined
}

/**
 * Send an interrupted visit elsewhere and remember it. Its hash stays a hash, because a
 * browser sends the query to the server but never the hash, which can hold a device code
 * or Telegram's launch data. It is kept as written: decoding it would break nested values.
 */
export function interrupt(name: 'login' | 'unavailable', { fullPath }: Pick<RouteLocationResolved, 'fullPath'>): RouteLocationRaw {
    const [page] = fullPath.split('#', 1)
    return { name, query: { redirect: page }, hash: fullPath.slice(page!.length) }
}

/** The internal page that `interrupt` remembered, with its hash. */
export function interrupted(route: Pick<RouteLocationResolved, 'query' | 'hash'>): string | undefined {
    const page = safeRedirect(route.query.redirect)
    return page && page + route.hash
}

export function guardSession(to: Pick<RouteLocationResolved, 'name' | 'meta' | 'params' | 'fullPath'>, config: Config, me: Me | null): RouteLocationRaw | undefined {
    const { auth } = config
    if (auth.setup_required) return to.name === 'setup' ? undefined : { name: 'setup' }
    if (!me) {
        if (to.meta.auth) return interrupt('login', to)
        if (to.name === 'setup' || (to.name === 'register' && !auth.registration_open)
            || (['forgot-password', 'reset-password'].some(name => name === to.name) && !auth.password_reset_enabled)) {
            return { name: 'login' }
        }
        return
    }

    const requiresVerification = auth.email_verification_required && !me.user.email_verified_at
    if (requiresVerification) return to.name === 'verify-email' ? undefined : { name: 'verify-email' }
    if (to.meta.guest || to.name === 'setup' || to.name === 'verify-email') return sessionLanding(me)
    if (to.meta.workspace && !me.memberships.some(item => item.workspace.slug === to.params.ws)) return sessionLanding(me)
}
