import { flushPromises, mount } from '@vue/test-utils'
import { defineComponent, nextTick, shallowRef } from 'vue'
import { QueryClient } from '@tanstack/vue-query'
import { expect, it, vi } from 'vitest'
import { createRealtime } from '@/realtime/adapter'
import { createRuntime, RuntimeKey } from '@/session/runtime'
import { trashKey } from '@/areas/trash/queries'
import { workKeys } from './queries'
import { useWorkRealtime } from './useWorkRealtime'

it('refreshes current workspace work snapshots and releases the previous workspace subscriptions', async () => {
  // Keyed by `<topic> <workspaceId>` so the test observes which workspace each topic is scoped to.
  const subscribed = new Map<string, { receive: (payload: unknown) => void }>()
  const connection = createRealtime({
    subscribe({ topic, params }, receive) {
      const key = `${topic} ${(params as { workspaceId?: string }).workspaceId}`
      subscribed.set(key, { receive })
      return () => { subscribed.delete(key) }
    },
    onReconnect: () => vi.fn(),
    disconnect: vi.fn(),
  })
  const workspace = shallowRef<string | undefined>('workspace-one')
  const queries = new QueryClient()
  const runtime = { ...createRuntime(), queries }
  const firstTasks = [...workKeys.tasks('workspace-one'), 'list']
  const secondTasks = [...workKeys.tasks('workspace-two'), 'list']
  const secondApprovals = [...workKeys.approvals('workspace-two'), 'list']
  const firstTrash = [...trashKey('workspace-one'), 'files']
  const secondTrash = [...trashKey('workspace-two'), 'files']
  queries.setQueryData(firstTrash, [])
  queries.setQueryData(secondTrash, [])
  queries.setQueryData(firstTasks, [])
  queries.setQueryData(secondTasks, [])
  queries.setQueryData(secondApprovals, [])

  const wrapper = mount(defineComponent({
    setup() {
      useWorkRealtime(workspace, shallowRef(connection))
      return () => null
    },
  }), { global: { provide: { [RuntimeKey]: runtime } } })

  expect(subscribed.has('workspace.task.updated workspace-one')).toBe(true)
  workspace.value = 'workspace-two'
  await nextTick()
  expect(subscribed.has('workspace.task.updated workspace-one')).toBe(false)
  subscribed.get('workspace.task.updated workspace-two')?.receive({ action: 'updated', task: { id: 'task' } })
  expect(subscribed.has('workspace.approval.updated workspace-two')).toBe(true)
  subscribed.get('workspace.approval.updated workspace-two')?.receive({ action: 'resolved', approval: { id: 'approval' } })
  await flushPromises()

  expect(queries.getQueryState(firstTasks)?.isInvalidated).toBe(false)
  expect(queries.getQueryState(secondTasks)?.isInvalidated).toBe(true)
  expect(queries.getQueryState(secondApprovals)?.isInvalidated).toBe(true)
  expect(queries.getQueryState(firstTrash)?.isInvalidated).toBe(false)
  expect(queries.getQueryState(secondTrash)?.isInvalidated).toBe(true)

  wrapper.unmount()
  expect(subscribed.size).toBe(0)
})
