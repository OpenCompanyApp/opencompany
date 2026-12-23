import { createRouter, createWebHistory, loadRouteLocation, START_LOCATION, type RouteLocationNormalized, type RouteRecordRaw } from 'vue-router'
// Part of the first script: a page that reports failed scripts cannot need one of its own.
import NavigationError from '@/pages/NavigationError.vue'
import AppShell from '@/shell/AppShell.vue'
import { areaRoutes } from '@/shell/nav'
import { configQuery, sessionQuery } from '@/session/queries'
import { guardSession, interrupt, sessionLanding } from '@/session/guards'
import type { createRuntime } from '@/session/runtime'

const routes: RouteRecordRaw[] = [
    { path: '/', name: 'home', component: NavigationError },
    { path: '/login', name: 'login', meta: { guest: true, title: 'Log in' }, component: () => import('@/pages/auth/Login.vue') },
    { path: '/register', name: 'register', meta: { guest: true, title: 'Create account' }, component: () => import('@/pages/auth/Register.vue') },
    { path: '/forgot-password', name: 'forgot-password', meta: { guest: true, title: 'Forgot Password' }, component: () => import('@/pages/auth/ForgotPassword.vue') },
    { path: '/reset-password/:token', name: 'reset-password', meta: { guest: true, title: 'Reset Password' }, component: () => import('@/pages/auth/ResetPassword.vue') },
    { path: '/verify-email', name: 'verify-email', meta: { auth: true, title: 'Email Verification' }, component: () => import('@/pages/auth/VerifyEmail.vue') },
    { path: '/confirm-password', name: 'confirm-password', meta: { auth: true, title: 'Confirm Password' }, component: () => import('@/pages/auth/ConfirmPassword.vue') },
    { path: '/device', name: 'device-sign-in', meta: { auth: true, title: 'Sign in a device' }, component: () => import('@/pages/auth/DeviceSignIn.vue') },
    { path: '/setup', name: 'setup', meta: { title: 'Setup' }, component: () => import('@/pages/workspace/Setup.vue') },
    { path: '/create-workspace', name: 'create-workspace', meta: { auth: true, title: 'Create Workspace' }, component: () => import('@/pages/workspace/Create.vue') },
    { path: '/invite/:token', name: 'invite', meta: { title: 'Invitation' }, component: () => import('@/pages/workspace/Invite.vue') },
    { path: '/unavailable', name: 'unavailable', component: NavigationError },
    {
        path: '/w/:ws',
        component: AppShell,
        meta: { auth: true, workspace: true },
        children: [
            { path: '', name: 'workspace-root', redirect: to => ({ name: 'chat', params: to.params, query: to.query }) },
            { path: 'dashboard', redirect: to => ({ name: 'chat', params: { ws: to.params.ws }, query: to.query }) },
            { path: 'messages', redirect: to => ({ name: 'chat', params: { ws: to.params.ws }, query: to.query }) },
            { path: 'messages/:id', redirect: to => {
                // A saved DM bookmark selects its path recipient, even when
                // stale channel, agent or message query filters accompany it.
                const query = { ...to.query }
                for (const key of ['channel', 'agent', 'message']) delete query[key]
                return { name: 'chat', params: { ws: to.params.ws }, query: { ...query, dm: to.params.id } }
            } },
            ...areaRoutes,
        ],
    },
    { path: '/:pathMatch(.*)*', name: 'not-found', component: NavigationError },
]

/**
 * Whether the server sends the page at `href`. Its answer also replaces an older copy in the
 * browser's cache, which would ask for the same missing script again.
 */
function serverSends(href: string) {
    return fetch(href, { cache: 'reload' }).then(response => response.ok, () => false)
}

export async function createAppRouter(runtime: ReturnType<typeof createRuntime>) {
    const { api, queries } = runtime
    const config = await queries.fetchQuery(configQuery(api))
    const router = createRouter({ history: createWebHistory(config.spa_base_path), routes })
    runtime.bindRouter(router)

    let latest: RouteLocationNormalized | undefined
    router.beforeEach(async (to, from) => {
        latest = to
        if (to.name === 'unavailable') return
        try {
            const settings = await queries.fetchQuery(configQuery(api))
            const me = to.query.verified === '1'
                ? await queries.fetchQuery({ ...sessionQuery(api), staleTime: 0 })
                : await queries.fetchQuery(sessionQuery(api))
            const redirect = guardSession(to, settings, me)
            if (redirect) return redirect
            if (to.name === 'home') return me ? sessionLanding(me) : { name: 'login' }
        } catch {
            return interrupt('unavailable', to)
        }

        try {
            await loadRouteLocation(to)
        } catch (error) {
            console.error(error)
            // A new build no longer has the old script, and some browsers never ask again for a
            // script that failed. A full page load solves both. The first page after a full load
            // never starts another one, so this cannot loop.
            const { href } = router.resolve(to.fullPath)
            const reload = from !== START_LOCATION && await serverSends(href)
            // The person opened another page in the meantime.
            if (latest !== to) return
            if (!reload) return interrupt('unavailable', to)
            window.location.assign(href)
            // Keep the open page until the browser replaces it.
            return new Promise<never>(() => {})
        }
    })
    router.afterEach((to, _, failure) => {
        if (!failure) document.title = to.meta.title ? `${to.meta.title} - ${config.app_name}` : config.app_name
    })
    return router
}
