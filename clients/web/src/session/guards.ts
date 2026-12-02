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

// This migration landing route goes away when Chat becomes a SPA area.
export function workspaceLanding(slug: string): RouteLocationRaw {
    return { name: 'workspace-shell', params: { ws: slug } }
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

export function guardSession(to: Pick<RouteLocationResolved, 'name' | 'meta' | 'params' | 'fullPath'>, config: Config, me: Me | null): RouteLocationRaw | undefined {
    const { auth } = config
    if (auth.setup_required) return to.name === 'setup' ? undefined : { name: 'setup' }
    if (!me) {
        if (to.meta.auth) return { name: 'login', query: { redirect: to.fullPath } }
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
