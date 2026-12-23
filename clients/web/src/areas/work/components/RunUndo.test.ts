import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { useToast } from '@/composables/useToast'
import { RuntimeKey } from '@/session/runtime'
import type { AgentRun } from '../types'
import RunUndo from './RunUndo.vue'

const run: AgentRun = {
  id: 'run', task_id: 'task', agent_id: 'scribe', channel_id: null, kind: 'assigned_task', status: 'completed',
  attempt_count: 1, max_attempts: 3, created_at: null, updated_at: null, started_at: null, finished_at: null,
  cancel_requested_at: null, heartbeat_at: null, undoable_changes: 4,
}

/** Mount the panel for a run and answer the undo with `answer`. */
async function open(changed: Partial<AgentRun>, answer: () => Response = () => Response.json({ reverted: 4, conflicts: [] })) {
  const posts: Request[] = []
  const api = createApiClient({ fetch: vi.fn(async (request: Request) => {
    if (request.method === 'POST') {
      posts.push(request)
      return answer()
    }
    return Response.json({ user: { id: 'me', name: 'Me' }, memberships: [{ role: 'member', workspace: { id: 'one', slug: 'one', name: 'One' } }] })
  }) })
  const queries = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity } } })
  queries.setQueryData(['workspace', 'one', 'documents'], [])
  const page = { template: '<div />' }
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/:ws/tasks/:id', name: 'task', component: page },
      { path: '/:ws/docs', name: 'docs', component: page },
      { path: '/:ws/tables/:tableId', name: 'table', component: page },
    ],
  })
  await router.push('/one/tasks/task')
  const wrapper = mount(RunUndo, {
    props: { run: { ...run, ...changed }, hasSubtasks: false },
    global: {
      plugins: [router, [VueQueryPlugin, { queryClient: queries }]],
      provide: { [RuntimeKey as symbol]: { api, queries } },
      stubs: {
        Icon: true,
        ConfirmDialog: {
          props: ['open', 'description'],
          emits: ['confirm'],
          template: `<div v-if="open" role="dialog">{{ description }}<button @click="$emit('confirm')">Confirm</button></div>`,
        },
      },
    },
  })
  await flushPromises()
  return { wrapper, posts, queries }
}

async function undo(wrapper: Awaited<ReturnType<typeof open>>['wrapper']) {
  await wrapper.get('button').trigger('click')
  await wrapper.get('[role="dialog"] button').trigger('click')
  await flushPromises()
}

it.each([
  ['there is nothing this person can undo', { undoable_changes: 0 }],
  ['the run can still make changes', { status: 'running' as const }],
])('offers nothing when %s', async (_, changed) => {
  const { wrapper } = await open(changed)
  expect(wrapper.find('section').exists()).toBe(false)
})

it('asks once, undoes the run with an intent key and refreshes the workspace', async () => {
  const { wrapper, posts, queries } = await open({})
  expect(wrapper.text()).toContain('This run left 4 changes')

  await wrapper.get('button').trigger('click')
  expect(wrapper.get('[role="dialog"]').text()).toContain('This takes back 4 changes.')
  expect(posts).toHaveLength(0)

  await wrapper.get('[role="dialog"] button').trigger('click')
  await flushPromises()
  expect(posts).toHaveLength(1)
  expect(new URL(posts[0].url).pathname).toBe('/api/v1/workspaces/one/agent-runs/run/revert')
  expect(posts[0].headers.get('Idempotency-Key')).toBeTruthy()
  expect(queries.getQueryState(['workspace', 'one', 'documents'])?.isInvalidated).toBe(true)

  // The refreshed run has nothing left to undo. The result stays on the page.
  await wrapper.setProps({ run: { ...run, undoable_changes: 0 } })
  expect(wrapper.get('[role="status"]').text()).toBe('4 changes undone.')
  expect(wrapper.find('button').exists()).toBe(false)
})

it('names what was skipped instead of claiming that everything is undone', async () => {
  const row = { subject_type: 'DataTableRow', operation: 'updated', title: 'Leads', table_id: 'leads' }
  const { wrapper } = await open({}, () => Response.json({
    reverted: 1,
    conflicts: [
      { subject_type: 'Document', subject_id: 'guide', operation: 'updated', title: 'Guide', table_id: null },
      { subject_type: 'Document', subject_id: 'guide', operation: 'created', title: 'Guide', table_id: null },
      { ...row, subject_id: 'first' },
      { ...row, subject_id: 'second' },
      { subject_type: 'ListItem', subject_id: 'gone', operation: 'updated', title: null, table_id: null },
    ],
  }))
  await undo(wrapper)

  expect(wrapper.get('[role="status"]').text()).toMatch(/^1 change undone\. 5 changes skipped, because/)
  expect(wrapper.findAll('li').map(item => item.text())).toEqual([
    'Guide', '2 rows in Leads', 'A list item that is no longer available',
  ])
  expect(wrapper.findAll('li a').map(link => link.attributes('href'))).toEqual(['/one/docs?document=guide', '/one/tables/leads'])
})

it('says so when nothing could be undone', async () => {
  const { wrapper } = await open({}, () => Response.json({
    reverted: 0,
    conflicts: [{ subject_type: 'Document', subject_id: 'guide', operation: 'updated', title: 'Guide', table_id: null }],
  }))
  await undo(wrapper)
  expect(wrapper.get('[role="status"]').text()).toMatch(/^Nothing was undone\. 1 change skipped, because/)
})

it('keeps the offer when the request fails', async () => {
  const { wrapper } = await open({}, () => Response.json({ code: 'forbidden', message: 'Only an admin can undo it.' }, { status: 403 }))
  await undo(wrapper)
  expect(useToast().toasts.value.at(-1)).toMatchObject({ type: 'error', description: 'Only an admin can undo it.' })
  expect(wrapper.get('button').text()).toBe('Undo this run')
})
