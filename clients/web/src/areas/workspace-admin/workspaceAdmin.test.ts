import { flushPromises, mount } from '@vue/test-utils'
import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { defineComponent, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import DangerZoneSettings from './DangerZoneSettings.vue'
import { useUpdateWorkspaceSettings } from './mutations'
import { adminKeys, useStorageDisks, useWorkspaceSettings } from './queries'
import { RuntimeKey, type createRuntime } from '@/session/runtime'

const current = vi.hoisted(() => ({ id: 'one', admin: true }))
vi.mock('@/session/useCurrentWorkspace', () => ({
  useCurrentWorkspace: () => ({ id: ref(current.id), isAdmin: ref(current.admin) }),
}))

function runtime() {
  const api = { GET: vi.fn(), PATCH: vi.fn(), POST: vi.fn() }
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return {
    api,
    queries,
    global: {
      plugins: [[VueQueryPlugin, { queryClient: queries }]] as [[typeof VueQueryPlugin, { queryClient: QueryClient }]],
      provide: { [RuntimeKey]: { api, queries } as unknown as ReturnType<typeof createRuntime> },
    },
  }
}

beforeEach(() => {
  current.id = 'one'
  current.admin = true
})

describe('workspace admin data', () => {
  it('updates only the workspace cache that received the settings patch', async () => {
    const { api, queries, global } = runtime()
    const old = { organization: { org_name: 'Other workspace' } }
    const settings = { organization: { org_name: 'Updated' } }
    api.PATCH.mockResolvedValue({ data: settings })
    queries.setQueryData(adminKeys.settings('two'), old)

    const wrapper = mount(defineComponent({
      setup() {
        const { mutateAsync } = useUpdateWorkspaceSettings()
        void mutateAsync(settings)
        return () => null
      },
    }), { global })

    await flushPromises()
    expect(api.PATCH).toHaveBeenCalledWith('/workspaces/{workspace}/settings', {
      params: { path: { workspace: 'one' } }, body: settings,
    })
    expect(queries.getQueryData(adminKeys.settings('one'))).toEqual(settings)
    expect(queries.getQueryData(adminKeys.settings('two'))).toEqual(old)
    wrapper.unmount()
  })

  it('does not request settings or disks for a non-admin member', async () => {
    current.admin = false
    const { api, global } = runtime()
    const wrapper = mount(defineComponent({
      setup() {
        useWorkspaceSettings()
        useStorageDisks()
        return () => null
      },
    }), { global })
    await flushPromises()
    expect(api.GET).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})

describe('settings command confirmation', () => {
  it('dispatches only after confirmation and displays the authorization failure', async () => {
    const { api, global } = runtime()
    api.POST.mockRejectedValue(new Error('Workspace owner access is required.'))
    const wrapper = mount(DangerZoneSettings, {
      global: {
        ...global,
        stubs: { Modal: { props: ['open'], template: '<div v-if="open"><slot/><slot name="footer"/></div>' } },
      },
    })

    const button = (text: string) => wrapper.findAll('button').find(item => item.text() === text)!
    await button('Reset').trigger('click')
    expect(api.POST).not.toHaveBeenCalled()
    await button('Cancel').trigger('click')
    expect(api.POST).not.toHaveBeenCalled()
    await button('Reset').trigger('click')
    await button('Confirm').trigger('click')
    await flushPromises()

    expect(api.POST).toHaveBeenCalledOnce()
    expect(api.POST).toHaveBeenCalledWith('/workspaces/{workspace}/settings/commands/{command}', {
      params: { path: { workspace: 'one', command: 'reset-memory' } },
    })
    expect(wrapper.get('[role="status"]').text()).toContain('Workspace owner access is required.')
    wrapper.unmount()
  })
})
