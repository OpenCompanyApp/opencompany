import { flushPromises, mount } from '@vue/test-utils'
import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { defineComponent, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import DangerZoneSettings from './DangerZoneSettings.vue'
import DiskConfigModal from './DiskConfigModal.vue'
import { useUpdateWorkspaceSettings } from './mutations'
import { adminKeys, useStorageDisks, useWorkspaceSettings } from './queries'
import { RuntimeKey, type createRuntime } from '@/session/runtime'

const modalStub = { props: ['open'], template: '<div v-if="open"><slot/><slot name="footer"/></div>' }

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
        stubs: { Modal: modalStub },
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
      params: { path: { workspace: 'one', command: 'reset-memory' }, header: { 'Idempotency-Key': expect.any(String) } },
    })
    expect(wrapper.get('[role="status"]').text()).toContain('Workspace owner access is required.')
    wrapper.unmount()
  })
})

it('hydrates a remote disk editor and preserves credentials omitted from the patch', async () => {
  const { api, global } = runtime()
  api.GET.mockResolvedValue({
    data: {
      region: 'eu-west-1', bucket: 'fixture', endpoint: null, host: null,
      port: null, username: null, root: null, has_key: true, has_secret: true, has_password: false,
    },
  })
  api.PATCH.mockResolvedValue({})
  const wrapper = mount(DiskConfigModal, {
    props: {
      open: true,
      disk: { id: 'disk', name: 'S3 fixture', driver: 's3', is_default: false, enabled: true, created_at: null, file_count: 0 },
    },
    global: { ...global, stubs: { Modal: modalStub } },
  })

  await flushPromises()
  expect(api.GET).toHaveBeenCalledWith(
    '/workspaces/{workspace}/storage-disks/{disk}/configuration',
    expect.objectContaining({ params: { path: { workspace: 'one', disk: 'disk' } } }),
  )
  const secretInputs = wrapper.findAll<HTMLInputElement>('input[type="password"]')
  expect(secretInputs).toHaveLength(2)
  expect(secretInputs.map(input => input.element.value)).toEqual(['', ''])
  expect(secretInputs.map(input => input.attributes('placeholder'))).toEqual(['••••••••', '••••••••'])
  await wrapper.get('input[placeholder="us-east-1"]').setValue('eu-west-2')
  await wrapper.findAll('button').find(button => button.text() === 'Save')!.trigger('click')
  await flushPromises()

  expect(api.PATCH).toHaveBeenCalledWith('/workspaces/{workspace}/storage-disks/{disk}', {
    params: { path: { workspace: 'one', disk: 'disk' } },
    body: { name: 'S3 fixture', config: { region: 'eu-west-2', bucket: 'fixture' } },
  })
  wrapper.unmount()
})
