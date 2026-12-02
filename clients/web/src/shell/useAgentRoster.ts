import { computed, watch, type Ref } from 'vue'
import { useRuntime } from '@/session/runtime'
import { agentKey, agentDetailKey, agentDirectoryKey, useAgentDirectory, type Agent } from '@/areas/agents-people/queries'
import type { createRealtime } from '@/realtime/adapter'
import type { User } from '@/types'
import { patchRecord } from '@/realtime/cache'

export function useAgentRoster(workspaceId: Ref<string | undefined>, realtime: Ref<ReturnType<typeof createRealtime> | undefined>) {
    const { queries } = useRuntime()
    const roster = useAgentDirectory(workspaceId)
    watch([workspaceId, realtime], ([id, connection], _, cleanup) => {
        if (!id || !connection) return
        const prefix = agentKey(id)
        const directoryKey = agentDirectoryKey(id)
        cleanup(connection.subscribe('workspace.agent.status', { workspaceId: id }, event => {
            const { id: agent, status, current_task } = event
            const fields = { status, current_task }
            const patched = patchRecord<Agent>(queries, directoryKey, agent, fields)
            queries.setQueryData<Agent>(agentDetailKey(id, agent), old => old ? { ...old, ...fields } : undefined)
            if (!patched?.some(record => record.id === agent) || queries.isFetching({ queryKey: directoryKey })) {
                void queries.invalidateQueries({ queryKey: directoryKey, exact: true })
            }
        }))
        cleanup(connection.subscribe('workspace.agent.updated', { workspaceId: id }, event => {
            void queries.invalidateQueries({ queryKey: directoryKey, exact: true })
            void queries.invalidateQueries({ queryKey: agentDetailKey(id, event.id) })
        }))
        cleanup(connection.onReconnect(() => { void queries.invalidateQueries({ queryKey: prefix }) }))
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
