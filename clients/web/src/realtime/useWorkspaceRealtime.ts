import { computed, shallowRef, watch, type Ref } from 'vue'
import { useClientConfig, useSession } from '@/session/runtime'
import { connectRealtime } from '.'
import type { createRealtime } from './adapter'
import { useToast } from '@/composables/useToast'
import { applyPresence } from './adapter'
import type { PresenceMember } from './topics'

/** Owns the socket for a mounted session and releases workspace listeners on switches. */
export function useWorkspaceRealtime(workspaceId: Ref<string | undefined>) {
    const { data: config } = useClientConfig()
    const { data: session, refetch } = useSession()
    const userId = computed(() => session.value?.user.id)
    const realtime = shallowRef<ReturnType<typeof createRealtime>>()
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
        }))
    }, { immediate: true })

    // TODO (agents/people area): add the versioned presence write endpoint and
    // restore activity-driven away state and heartbeat. Reverb owns the roster today.
    const currentPresence = computed(() => {
        const self = userId.value ? onlineUsers.value.get(userId.value) : undefined
        return self?.presence === 'away' || self?.presence === 'busy' ? self.presence : self ? 'online' : 'offline'
    })
    return { realtime, onlineUsers, currentPresence }
}
