import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { expect, it, vi } from 'vitest'
import { createApiClient } from '@/api/client'
import { RuntimeKey } from '@/session/runtime'
import AgentPage from './AgentPage.vue'

const agent = {
  id: 'scribe', workspace_id: 'one', name: 'Scribe', avatar_url: null, agent_type: 'writer', brain: null,
  status: 'idle', presence: 'online', current_task: null, manager_id: 'me', docs_folder_id: 'folder',
  is_ephemeral: false, awaiting_approval_id: null, awaiting_delegation_ids: [], must_wait_for_approval: false,
  last_seen_at: null, sleeping_until: null, sleeping_reason: null, bootstrapped_at: null, has_computer: false,
  created_at: '2026-12-23T00:00:00Z',
}
const overview = {
  identity: { name: 'Scribe', emoji: '🤖', type: 'writer', description: '' },
  manager: null, direct_reports: [], tools: [], tool_groups: [],
  vfs_policy: { interface_enabled: false, summary: [], rows: [] },
  grants: { integration_keys: [], channel_ids: [], document_folder_ids: [], file_folder_ids: [] },
  channels: [], document_folders: [], file_folders: [], task_counts: { completed: 0, total: 0 }, recent_tasks: [],
}

/** Open the page as `me` with a workspace role and the agent's manager. */
async function open(role: string, manager_id: string) {
  const responses: Record<string, unknown> = {
    '/api/v1/me': { user: { id: 'me', name: 'Me' }, memberships: [{ role, workspace: { id: 'one', slug: 'one', name: 'One' } }] },
    '/api/v1/workspaces/one/agents/scribe': { ...agent, manager_id },
    '/api/v1/workspaces/one/agents/scribe/overview': overview,
    '/api/v1/workspaces/one/agents/scribe/identity-files': {
      files: [{ id: 'file', title: 'IDENTITY.md', kind: 'identity', content: '# Keeper', updated_at: null }],
    },
  }
  const send = vi.fn(async (request: Request) => Response.json(responses[new URL(request.url).pathname]))
  const api = createApiClient({ fetch: send })
  const queries = new QueryClient()
  const page = { template: '<div />' }
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/:ws/agents/:id', name: 'agent', component: page },
      { path: '/:ws/chat', name: 'chat', component: page },
      { path: '/:ws/org', name: 'org', component: page },
      { path: '/:ws/integrations', name: 'integrations', component: page },
    ],
  })
  await router.push('/one/agents/scribe')
  const wrapper = mount(AgentPage, {
    props: { id: 'scribe' },
    global: { plugins: [router, [VueQueryPlugin, { queryClient: queries }]], provide: { [RuntimeKey as symbol]: { api, queries } } },
  })
  await flushPromises()
  const tab = wrapper.findAll('button').find(button => button.text() === 'Identity')
  return { wrapper, tab, requested: () => send.mock.calls.map(([request]) => new URL(request.url).pathname) }
}

it.each([['member', 'me'], ['viewer', 'me'], ['admin', 'someone']])(
  'shows prompt files to a %s when the manager is %s', async (role, manager) => {
    const { wrapper, tab, requested } = await open(role, manager)
    await tab?.trigger('click')
    await flushPromises()
    expect(requested()).toContain('/api/v1/workspaces/one/agents/scribe/identity-files')
    expect(wrapper.get('textarea').element.value).toBe('# Keeper')
  },
)

it.each(['member', 'approver', 'viewer'])('offers no prompt files to a %s who manages another agent', async role => {
  const { wrapper, tab, requested } = await open(role, 'someone')
  expect(wrapper.text()).toContain('Scribe')
  expect(tab).toBeUndefined()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  expect(requested()).not.toContain('/api/v1/workspaces/one/agents/scribe/identity-files')
})
