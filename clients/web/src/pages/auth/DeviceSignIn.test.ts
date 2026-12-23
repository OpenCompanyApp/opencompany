import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { sessionKey } from '@/session/queries'
import { RuntimeKey } from '@/session/runtime'
import DeviceSignIn from './DeviceSignIn.vue'

const lookup = '/api/v1/auth/device-sign-ins/lookup'
const pending = { device_name: 'oc on pi-kitchen', scopes: ['workspace.read'], expires_at: '2026-12-23T18:00:00Z' }

/** Open the page with a filled-in code, as a member of two workspaces. */
async function open(respond: (path: string) => Response) {
  document.cookie = 'XSRF-TOKEN=test'
  const requests: { path: string, body: unknown }[] = []
  const api = createApiClient({
    fetch: vi.fn(async (request: Request) => {
      const path = new URL(request.url).pathname
      requests.push({ path, body: await request.json() })
      return respond(path)
    }),
  })
  const queries = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity } } })
  queries.setQueryData(sessionKey, {
    user: { name: 'Ada' },
    memberships: ['one', 'two'].map(id => ({ role: 'member', workspace: { id, name: `Workspace ${id}` } })),
  })
  const page = { template: '<div />' }
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/device', component: page },
      { path: '/', name: 'home', component: page },
      { path: '/create-workspace', name: 'create-workspace', component: page },
    ],
  })
  await router.push('/device#bcdf-ghjk')
  const wrapper = mount(DeviceSignIn, {
    global: { plugins: [router, [VueQueryPlugin, { queryClient: queries }]], provide: { [RuntimeKey as symbol]: { api, queries } } },
  })
  await flushPromises()
  const press = async (label: string) => {
    await wrapper.findAll('button').find(button => button.text() === label)?.trigger('click')
    await flushPromises()
  }
  const submit = async () => {
    await wrapper.get('form').trigger('submit')
    await flushPromises()
  }
  return { wrapper, requests, press, submit }
}

const found = (path: string) => path === lookup ? Response.json(pending) : new Response(null, { status: 204 })

it('fills in a code from the link, and sends nothing before the person acts', async () => {
  const { wrapper, requests, submit } = await open(found)
  expect(wrapper.get('input').element.value).toBe('BCDF-GHJK')
  expect(requests).toEqual([])
  await submit()
  expect(requests).toEqual([{ path: lookup, body: { user_code: 'BCDF-GHJK' } }])
  expect(wrapper.text()).toContain('oc on pi-kitchen')
  expect(wrapper.text()).toContain('Read everything you can see in the workspace')
  expect(wrapper.text()).not.toContain('Make changes')
})

it.each([
  ['Approve', 'approve', 'Device approved'],
  ['Deny', 'deny', 'Device refused'],
])('answers %s in the chosen workspace', async (label, action, result) => {
  const { wrapper, requests, press, submit } = await open(found)
  await submit()
  await wrapper.get('input[value="two"]').setValue()
  await press(label)
  expect(requests.at(-1)).toEqual({
    path: `/api/v1/workspaces/two/device-sign-ins/${action}`, body: { user_code: 'BCDF-GHJK' },
  })
  expect(wrapper.text()).toContain(result)
})

it('returns to the code when it expired before the answer', async () => {
  const { wrapper, press, submit } = await open(path => path === lookup
    ? Response.json(pending)
    : Response.json({ message: 'Not found.', code: 'not_found' }, { status: 404 }))
  await submit()
  await press('Approve')
  expect(wrapper.get('[role="alert"]').text()).toContain('not valid or has expired')
  expect(wrapper.find('form').exists()).toBe(true)
})

it('keeps the question open when the role does not allow the access', async () => {
  const { wrapper, press, submit } = await open(path => path === lookup
    ? Response.json(pending)
    : Response.json({ message: 'The requested token scopes exceed your workspace access.', code: 'forbidden' }, { status: 403 }))
  await submit()
  await press('Approve')
  expect(wrapper.get('[role="alert"]').text()).toContain('exceed your workspace access')
  expect(wrapper.text()).toContain('Allow this device?')
})
