import { computed, watch, type Ref } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import type { components } from '@/api/schema'
import { requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { workspaceKey } from '@/session/queries'
import { invalidateResource, patchRecord } from '@/realtime/cache'
import type { createRealtime } from '@/realtime/adapter'
import type { User } from '@/types'

type Agent = components['schemas']['Agent']
export const agentRosterKey = (id: string) => [...workspaceKey(id), 'agents', 'rail'] as const

export function useAgentRoster(workspaceId: Ref<string | undefined>, realtime: Ref<ReturnType<typeof createRealtime> | undefined>) {
    const { api, queries } = useRuntime()
    const roster = useQuery({
        queryKey: computed(() => agentRosterKey(workspaceId.value ?? '')),
        enabled: computed(() => !!workspaceId.value),
        queryFn: async ({ queryKey: [, workspace], signal }) => {
            const agents: Agent[] = []
            let cursor: string | undefined
            do {
                const page = requireData(await api.GET('/workspaces/{workspace}/agents', {
                    params: { path: { workspace }, query: { cursor } },
                    signal,
                }))
                agents.push(...page.data)
                cursor = page.meta.next_cursor ?? undefined
            } while (cursor)
            return agents
        },
    })

    watch([workspaceId, realtime], ([id, connection], _, cleanup) => {
        if (!id || !connection) return
        const key = agentRosterKey(id)
        cleanup(connection.subscribe('workspace.agent.status', { workspaceId: id }, event => {
            const items = patchRecord<Agent>(queries, key, event.id, { status: event.status, current_task: event.currentTask })
            // A previously unloaded agent signals a roster change rather than a partial record.
            if (!items?.some(agent => agent.id === event.id) || queries.isFetching({ queryKey: key })) {
                void invalidateResource(queries, key)
            }
        }))
        cleanup(connection.onReconnect(() => { void invalidateResource(queries, key) }))
    }, { immediate: true })

    const agents = computed<User[]>(() => (roster.data.value ?? [])
        .filter(agent => agent.agent_type !== 'system')
        .map(agent => ({
            id: agent.id,
            name: agent.name,
            type: 'agent',
            avatar: agent.avatar_url ?? undefined,
            status: agent.status ?? undefined,
            agentType: agent.agent_type ?? undefined,
            currentTask: agent.current_task ?? undefined,
        })))

    return { agents, loading: roster.isPending, loadError: roster.isError }
}
