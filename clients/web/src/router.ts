import { createRouter, createWebHistory, type RouteRecordRaw } from 'vue-router'
import AppShell from '@/shell/AppShell.vue'
import { areaRoutes, legacyHref, nav } from '@/shell/nav'
import { configQuery, sessionQuery } from '@/session/queries'
import { guardSession, sessionLanding } from '@/session/guards'
import type { createRuntime } from '@/session/runtime'

const routes: RouteRecordRaw[] = [
    { path: '/', name: 'home', component: () => import('@/pages/NavigationError.vue') },
    { path: '/login', name: 'login', meta: { guest: true, title: 'Log in' }, component: () => import('@/pages/auth/Login.vue') },
    { path: '/register', name: 'register', meta: { guest: true, title: 'Create account' }, component: () => import('@/pages/auth/Register.vue') },
    { path: '/forgot-password', name: 'forgot-password', meta: { guest: true, title: 'Forgot Password' }, component: () => import('@/pages/auth/ForgotPassword.vue') },
    { path: '/reset-password/:token', name: 'reset-password', meta: { guest: true, title: 'Reset Password' }, component: () => import('@/pages/auth/ResetPassword.vue') },
    { path: '/verify-email', name: 'verify-email', meta: { auth: true, title: 'Email Verification' }, component: () => import('@/pages/auth/VerifyEmail.vue') },
    { path: '/confirm-password', name: 'confirm-password', meta: { auth: true, title: 'Confirm Password' }, component: () => import('@/pages/auth/ConfirmPassword.vue') },
    { path: '/setup', name: 'setup', meta: { title: 'Setup' }, component: () => import('@/pages/workspace/Setup.vue') },
    { path: '/create-workspace', name: 'create-workspace', meta: { auth: true, title: 'Create Workspace' }, component: () => import('@/pages/workspace/Create.vue') },
    { path: '/invite/:token', name: 'invite', meta: { title: 'Invitation' }, component: () => import('@/pages/workspace/Invite.vue') },
    { path: '/unavailable', name: 'unavailable', component: () => import('@/pages/NavigationError.vue') },
    {
        path: '/w/:ws',
        component: AppShell,
        meta: { auth: true, workspace: true },
        children: [
            { path: '', name: 'workspace-root', component: () => import('@/shell/WorkspaceLanding.vue') },
            { path: 'shell', name: 'workspace-shell', component: () => import('@/shell/WorkspaceLanding.vue') },
            ...areaRoutes,
        ],
    },
    { path: '/:pathMatch(.*)*', name: 'not-found', component: () => import('@/pages/NavigationError.vue') },
]

export async function createAppRouter(runtime: ReturnType<typeof createRuntime>) {
    const { api, queries } = runtime
    const config = await queries.fetchQuery(configQuery(api))
    const router = createRouter({ history: createWebHistory(config.spa_base_path), routes })
    runtime.bindRouter(router)

    router.beforeEach(async to => {
        if (to.name === 'unavailable') return
        try {
            const settings = await queries.fetchQuery(configQuery(api))
            const me = to.query.verified === '1'
                ? await queries.fetchQuery({ ...sessionQuery(api), staleTime: 0 })
                : await queries.fetchQuery(sessionQuery(api))
            const redirect = guardSession(to, settings, me)
            if (redirect) return redirect
            if (to.name === 'home') return me ? sessionLanding(me) : { name: 'login' }
            if (to.name === 'workspace-root') {
                const slug = String(to.params.ws)
                const chat = nav.find(item => item.id === 'chat')
                if (chat?.route) return { name: chat.route, params: { ws: slug } }
                window.location.replace(legacyHref(slug, chat?.legacy_href ?? 'chat'))
                return false
            }
        } catch {
            return { name: 'unavailable', query: { redirect: to.fullPath } }
        }
    })
    router.afterEach((to, _, failure) => {
        if (!failure) document.title = to.meta.title ? `${to.meta.title} - ${config.app_name}` : config.app_name
    })
    return router
}
