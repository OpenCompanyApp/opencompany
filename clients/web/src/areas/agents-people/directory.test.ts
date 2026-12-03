import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { defineComponent, ref } from 'vue'
import { expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { createRealtime, type RealtimeTransport } from '@/realtime/adapter'
import { RuntimeKey } from '@/session/runtime'
import { useAgentRoster } from '@/shell/useAgentRoster'
import { agentDirectoryKey, useAgentDirectory } from './queries'

it('loads one directory for the roster and routine picker and patches both on realtime status', async () => {
  const workspace = ref('one')
  const records = [
    { id: 'worker', name: 'Worker', status: 'idle', agent_type: 'writer' },
    { id: 'system', name: 'System', status: 'idle', agent_type: 'system' },
  ]
  const send = vi.fn(async () => Response.json({ data: records, meta: { next_cursor: null } }))
  const api = createApiClient({ fetch: send })
  const queries = new QueryClient()
  const subscribe = vi.fn<RealtimeTransport['subscribe']>(() => () => {})
  const realtime = ref(createRealtime({ subscribe, onReconnect: () => () => {}, disconnect() {} }))
  const wrapper = mount(defineComponent({
    setup() {
      const { agents } = useAgentRoster(workspace, realtime)
      const { data: picker } = useAgentDirectory(workspace)
      return { agents, picker }
    },
    template: '<div />',
  }), {
    global: {
      plugins: [[VueQueryPlugin, { queryClient: queries }]],
      provide: { [RuntimeKey]: { api, queries } },
    },
  })
  try {
    await flushPromises()
    expect(send).toHaveBeenCalledOnce()
    expect(wrapper.vm.agents.map(agent => agent.id)).toEqual(['worker'])
    expect(wrapper.vm.picker).toEqual(records)
    queries.setQueryData(agentDirectoryKey('other'), records)
    const receive = subscribe.mock.calls.find(([selection]) => selection.topic === 'workspace.agent.status')?.[1]
    expect(receive).toBeDefined()
    receive?.({ id: 'worker', status: 'working', current_task: 'Writing' })
    await flushPromises()
    expect(wrapper.vm.agents[0].status).toBe('working')
    expect(wrapper.vm.picker?.[0].status).toBe('working')
    expect(queries.getQueryData(agentDirectoryKey('other'))).toEqual(records)
    expect(send).toHaveBeenCalledOnce()
  } finally {
    wrapper.unmount()
    queries.clear()
  }
})
