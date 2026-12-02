import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { RuntimeKey } from '@/session/runtime'
import type { WorkspaceFile } from '../../types'
import FilePreview from './FilePreview.vue'

const workspaceId = 'workspace-id'
const file: WorkspaceFile = {
  id: 'notes-id',
  kind: 'file',
  name: 'notes.txt',
  description: null,
  mime_type: 'text/plain',
  download_url: '/cookie-navigation-link',
  owner: null,
  folder_id: null,
  disk_id: null,
  size_bytes: 12,
  child_count: null,
  created_at: null,
  updated_at: null,
}

function preview(api: ReturnType<typeof createApiClient>, entry = file) {
  return mount(FilePreview, {
    props: { workspaceId, file: entry, path: '/', writable: false },
    global: {
      provide: { [RuntimeKey]: { api } },
      stubs: {
        Slideover: { template: '<div><slot name="header" /><slot /></div>' },
        DialogTitle: true,
        DialogDescription: true,
        Icon: true,
      },
    },
  })
}

afterEach(() => vi.unstubAllGlobals())

it('loads preview text through the configured API origin and bearer transport', async () => {
  const fetch = vi.fn(async (_: Request) => new Response('Meeting notes'))
  const api = createApiClient({
    fetch,
    platform: { apiBaseUrl: 'https://files.example/api/v1', credentials: 'bearer', getToken: async () => 'device-token' },
  })
  const wrapper = preview(api)
  try {
    await flushPromises()
    expect(wrapper.get('pre').text()).toBe('Meeting notes')
    const request = fetch.mock.calls[0][0]
    expect(request.url).toBe('https://files.example/api/v1/workspaces/workspace-id/files/notes-id/download')
    expect(request.headers.get('Authorization')).toBe('Bearer device-token')
    expect(request.credentials).toBe('omit')
  } finally {
    wrapper.unmount()
  }
})

it('renders an empty text file when the client skips parsing a zero-length response', async () => {
  const wrapper = preview(createApiClient({
    fetch: async () => new Response(null, { headers: { 'Content-Length': '0' } }),
  }))
  try {
    await flushPromises()
    expect(wrapper.get('pre').text()).toBe('')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  } finally {
    wrapper.unmount()
  }
})

it('reports an expired session through the API client and displays a preview error', async () => {
  const onUnauthorized = vi.fn()
  const wrapper = preview(createApiClient({
    fetch: async () => Response.json({ code: 'unauthenticated', message: 'Session expired' }, { status: 401 }),
    onUnauthorized,
  }))
  try {
    await flushPromises()
    expect(onUnauthorized).toHaveBeenCalledOnce()
    expect(wrapper.get('[role="alert"]').text()).toBe('Could not load preview.')
  } finally {
    wrapper.unmount()
  }
})

it('aborts old previews and revokes blob URLs on replacement or close', async () => {
  const createObjectURL = vi.fn(() => 'blob:preview')
  const revokeObjectURL = vi.fn()
  vi.stubGlobal('URL', class extends URL {
    static createObjectURL = createObjectURL
    static revokeObjectURL = revokeObjectURL
  })
  let finishOld!: (response: Response) => void
  const fetch = vi.fn<(request: Request) => Promise<Response>>()
    .mockImplementationOnce(() => new Promise(resolve => { finishOld = resolve }))
    .mockResolvedValueOnce(new Response('pdf bytes'))
  const wrapper = preview(createApiClient({ fetch }))
  try {
    await flushPromises()
    await wrapper.setProps({ file: { ...file, id: 'pdf-id', name: 'file.pdf', mime_type: 'application/pdf' } })
    await flushPromises()
    expect(fetch.mock.calls[0][0].signal.aborted).toBe(true)
    expect(wrapper.get('iframe').attributes('src')).toBe('blob:preview')
    expect(createObjectURL).toHaveBeenCalledWith(expect.objectContaining({ type: 'application/pdf' }))
    finishOld(new Response('Stale preview'))
    await flushPromises()
    expect(wrapper.get('iframe').attributes('src')).toBe('blob:preview')
    await wrapper.setProps({ file: null })
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith('blob:preview')
  } finally {
    wrapper.unmount()
  }
})
