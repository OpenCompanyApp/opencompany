import { createMemoryHistory, createRouter } from 'vue-router'
import { describe, expect, it } from 'vitest'
import type { components } from '@/api/schema'
import { guardSession, interrupt, interrupted, safeRedirect } from './guards'

const component = { template: '<div />' }
const router = createRouter({
    history: createMemoryHistory(),
    routes: [
        { path: '/login', name: 'login', meta: { guest: true }, component },
        { path: '/setup', name: 'setup', component },
        { path: '/register', name: 'register', meta: { guest: true }, component },
        { path: '/verify-email', name: 'verify-email', meta: { auth: true }, component },
        { path: '/w/:ws/chat', name: 'chat', meta: { auth: true, workspace: true }, component },
    ],
})
const config: components['schemas']['ClientConfig'] = {
    app_name: 'OpenCompany', version: 'test', spa_base_path: '/next',
    auth: { setup_required: false, registration_open: false, password_reset_enabled: true, email_verification_required: true },
    uploads: { max_file_size_bytes: 10 },
    realtime: null,
}
const me: components['schemas']['Me'] = {
    user: { id: 'human', type: 'human', name: 'Human', email: 'user@example.test', avatar_url: null, email_verified_at: '2026-01-01T00:00:00Z', created_at: '2026-01-01T00:00:00Z' },
    memberships: [{ role: 'owner', workspace: { id: 'tenant', slug: 'friendly', name: 'Friendly', icon: null, color: null } }],
}

describe('session guard', () => {
    it('requires setup before processing a first-run route', () => {
        const firstRun = { ...config, auth: { ...config.auth, setup_required: true } }
        expect(guardSession(router.resolve('/login'), firstRun, null)).toEqual({ name: 'setup' })
        expect(guardSession(router.resolve('/setup'), firstRun, null)).toBeUndefined()
    })

    it('routes guests to login and remembers the intended internal page', () => {
        expect(guardSession(router.resolve('/w/friendly/chat'), config, null))
            .toEqual({ name: 'login', query: { redirect: '/w/friendly/chat' }, hash: '' })
        expect(guardSession(router.resolve('/register'), config, null)).toEqual({ name: 'login' })
        expect(safeRedirect('//other.example/path')).toBeUndefined()
        expect(safeRedirect('/\\other.example/path')).toBeUndefined()
        expect(safeRedirect('/w/friendly/chat?tab=one')).toBe('/w/friendly/chat?tab=one')
    })

    it('keeps the hash of an interrupted visit out of the query', () => {
        const login = router.resolve(guardSession(router.resolve('/w/friendly/chat?tab=one#BCDF-GHJK'), config, null)!)
        expect(login.fullPath).toBe('/login?redirect=/w/friendly/chat?tab=one#BCDF-GHJK')

        const nested = `#${new URLSearchParams({ data: new URLSearchParams({ user: '{"id":1}', date: '2' }).toString() })}`
        for (const page of ['/w/friendly/chat?tab=one#BCDF-GHJK', `/w/friendly/chat${nested}`, '/w/friendly/chat']) {
            const visit = router.resolve(interrupt('login', router.resolve(page)))
            expect(interrupted(visit)).toBe(page)
            expect(interrupted(router.resolve(visit.fullPath))).toBe(page)
        }
        expect(interrupted(router.resolve('/login?redirect=//other.example#BCDF-GHJK'))).toBeUndefined()
    })

    it('requires verification and only resolves member workspaces by slug', () => {
        const unverified = { ...me, user: { ...me.user, email_verified_at: null } }
        expect(guardSession(router.resolve('/w/friendly/chat'), config, unverified)).toEqual({ name: 'verify-email' })
        expect(guardSession(router.resolve('/verify-email'), config, unverified)).toBeUndefined()
        expect(guardSession(router.resolve('/w/friendly/chat'), config, me)).toBeUndefined()
        expect(guardSession(router.resolve('/w/tenant/chat'), config, me))
            .toEqual({ name: 'chat', params: { ws: 'friendly' } })
        expect(guardSession(router.resolve('/login'), config, { ...me, memberships: [] })).toEqual({ name: 'create-workspace' })
    })
})
