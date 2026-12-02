import { computed, watch, type Ref } from 'vue'
import { useRuntime } from '@/session/runtime'
import { agentKey, agentDetailKey, useAgentDirectory } from '@/areas/agents-people/queries'
import type { createRealtime } from '@/realtime/adapter'
import type { User } from '@/types'

export function useAgentRoster(workspaceId: Ref<string | undefined>, realtime: Ref<ReturnType<typeof createRealtime> | undefined>) {
    const { queries } = useRuntime()
    const roster = useAgentDirectory(workspaceId)
    watch([workspaceId, realtime], ([id, connection], _, cleanup) => {
        if (!id || !connection) return
        const prefix = agentKey(id)
        cleanup(connection.subscribe('workspace.agent.updated', { workspaceId: id }, event => {
            void queries.invalidateQueries({ queryKey: [...prefix, 'rail'], exact: true })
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
