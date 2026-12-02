import { computed, inject, provide, shallowRef, watch, type InjectionKey, type Ref } from 'vue'
import { useClientConfig, useRuntime, useSession } from '@/session/runtime'
import { connectRealtime } from '.'
import type { createRealtime } from './adapter'
import { useToast } from '@/composables/useToast'
import { applyPresence } from './adapter'
import type { PresenceMember } from './topics'
import { personKey } from '@/areas/agents-people/queries'
import { usePresence } from '@/areas/agents-people/usePresence'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

const WorkspaceRealtimeKey: InjectionKey<Ref<ReturnType<typeof createRealtime> | undefined>> = Symbol('workspace realtime')

/** Views subscribe to the shell's connection without opening a second socket. */
export function useRealtimeConnection() {
    return inject(WorkspaceRealtimeKey, () => shallowRef(undefined), true)
}

/** Owns the socket for a mounted session and releases workspace listeners on switches. */
export function useWorkspaceRealtime(workspaceId: Ref<string | undefined>) {
    const { queries } = useRuntime()
    const { role } = useCurrentWorkspace()
    const canPublish = computed(() => !!role.value && role.value !== 'viewer')
    const localPresence = usePresence(workspaceId, canPublish)
    const { data: config } = useClientConfig()
    const { data: session, refetch } = useSession()
    const userId = computed(() => session.value?.user.id)
    const realtime = shallowRef<ReturnType<typeof createRealtime>>()
    provide(WorkspaceRealtimeKey, realtime)
    const toast = useToast()
    const onlineUsers = shallowRef(new Map<string, PresenceMember>())

    watch([() => config.value?.realtime, userId, workspaceId], ([settings, user, id], _, cleanup) => {
        if (!settings || !user || !id) return
        let current = true
        cleanup(() => {
            current = false
            realtime.value?.disconnect()
            realtime.value = undefined
        })
        void connectRealtime(settings, {
            workspaceId: id,
            refreshCredentials: async () => (await refetch()).data?.user.id === user,
            onError: error => { if (current) toast.error('Realtime unavailable', error.message) },
        }).then(connection => {
            if (current) realtime.value = connection
            else connection.disconnect()
        }, error => {
            if (current) toast.error('Realtime unavailable', error instanceof Error ? error.message : undefined)
        })
    }, { immediate: true })

    watch([realtime, workspaceId], ([connection, id], _, cleanup) => {
        onlineUsers.value = new Map()
        if (!connection || !id) return
        cleanup(connection.subscribe('workspace.presence', { workspaceId: id }, event => {
            onlineUsers.value = applyPresence(onlineUsers.value, event)
            if (event.type === 'updated') void queries.invalidateQueries({ queryKey: personKey(id) })
        }))
        cleanup(connection.onReconnect(() => { void queries.invalidateQueries({ queryKey: personKey(id) }) }))
    }, { immediate: true })
    const currentPresence = computed(() => {
        if (canPublish.value) return localPresence.value
        const self = userId.value ? onlineUsers.value.get(userId.value) : undefined
        return self?.presence === 'away' || self?.presence === 'busy' ? self.presence : self ? 'online' : 'offline'
    })
    return { realtime, onlineUsers, currentPresence }
}
