import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import type { components } from '@/api/schema'
import App from '@/App.vue'
import { createAppRouter } from './router'
import { createRuntime } from './session/runtime'

// The script of this page fails to load, every time.
vi.mock('@/pages/auth/Register.vue', () => { throw new Error('Failed to fetch dynamically imported module') })
vi.mock('@/pages/auth/Login.vue', () => ({ default: { template: '<h1>Log in</h1>' } }))

const config: components['schemas']['ClientConfig'] = {
    app_name: 'OpenCompany', version: 'test', spa_base_path: '/',
    auth: { setup_required: false, registration_open: true, password_reset_enabled: true, email_verification_required: false },
    uploads: { max_file_size_bytes: 10 },
    realtime: null,
}

/** Open the app at `path` as a guest. `server` answers a request for a page. */
async function open(path: string, server: () => Promise<Response>) {
    const assign = vi.fn()
    const pages = vi.fn(server)
    vi.stubGlobal('location', Object.assign(new URL(path, window.location.href), { assign }))
    vi.stubGlobal('fetch', pages)
    vi.spyOn(console, 'error').mockImplementation(() => {})

    const runtime = createRuntime()
    runtime.api = createApiClient({ fetch: async request => request.url.endsWith('/client-config')
        ? Response.json(config)
        : Response.json({ code: 'unauthenticated', message: 'Sign in.' }, { status: 401 }) })
    const router = await createAppRouter(runtime)
    const app = mount(App, { global: { plugins: [router] } })
    const settled = () => vi.waitFor(async () => {
        await flushPromises()
        expect(app.find('h1').exists()).toBe(true)
    })
    await settled()
    return { app, assign, pages, router }
}

afterEach(() => vi.unstubAllGlobals())

it('shows the error page when the server cannot be reached', async () => {
    const { app, assign, router } = await open('/login', () => Promise.reject(new TypeError('Failed to fetch')))
    await router.push('/register?plan=team#code')

    expect(app.text()).toContain('Could not load OpenCompany')
    expect(app.findAll('a').find(link => link.text() === 'Try again')?.attributes('href')).toBe('/register?plan=team#code')
    expect(assign).not.toHaveBeenCalled()
})

it('shows the error page while the server answers with an error', async () => {
    const { app, assign, router } = await open('/login', async () => new Response(null, { status: 502 }))
    await router.push('/register')

    expect(app.text()).toContain('Could not load OpenCompany')
    expect(assign).not.toHaveBeenCalled()
})

it('loads the page once in full when the server has another build', async () => {
    const { app, assign, pages, router } = await open('/login', async () => new Response('<!doctype html>'))
    void router.push('/register?plan=team#code')
    await vi.waitFor(() => expect(assign).toHaveBeenCalled())
    await flushPromises()

    expect(assign.mock.calls).toEqual([['/register?plan=team#code']])
    // The answer replaces an old copy in the browser's cache, which names the missing script.
    expect(pages.mock.calls).toEqual([['/register?plan=team#code', { cache: 'reload' }]])
    // The open page stays until the browser replaces it.
    expect(app.text()).toBe('Log in')
})

it('never loads a page in full again right after a full load', async () => {
    const { app, assign } = await open('/register', async () => new Response('<!doctype html>'))

    expect(app.text()).toContain('Could not load OpenCompany')
    expect(assign).not.toHaveBeenCalled()
})

it('leaves the person on the page they opened in the meantime', async () => {
    let answer!: (response: Response) => void
    const { app, assign, pages, router } = await open('/login', () => new Promise(resolve => { answer = resolve }))
    const failed = router.push('/register')
    await vi.waitFor(() => expect(pages).toHaveBeenCalled())
    await router.push('/nowhere')
    answer(new Response('<!doctype html>'))
    await failed

    expect(app.text()).toContain('Page not found')
    expect(assign).not.toHaveBeenCalled()
})
