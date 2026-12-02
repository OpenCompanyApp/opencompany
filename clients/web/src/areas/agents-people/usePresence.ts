import { ref, watch, type Ref } from 'vue'
import { useMutation } from '@tanstack/vue-query'
import type { components } from '@/api/schema'
import { useRuntime } from '@/session/runtime'

const AWAY_AFTER = 5 * 60 * 1000
const HEARTBEAT = 30 * 1000
type Presence = components['schemas']['PresenceUpdate']['presence']

/** Owns the activity timers for the mounted workspace and publishes through the API. */
export function usePresence(workspaceId: Ref<string | undefined>, canWrite: Ref<boolean>) {
  const { api } = useRuntime()
  const presence = ref<Presence>('offline')
  const heartbeat = useMutation({
    scope: { id: 'my-presence' },
    mutationFn: async ({ workspace, presence }: { workspace: string; presence: Presence }) => {
      await api.PUT('/workspaces/{workspace}/people/me/presence', {
        params: { path: { workspace } }, body: { presence },
      })
    },
  })

  watch([workspaceId, canWrite], ([workspace, writable], _, cleanup) => {
    if (!workspace || !writable) {
      presence.value = 'offline'
      return
    }

    let away: ReturnType<typeof setTimeout> | undefined
    const publish = () => heartbeat.mutate({ workspace, presence: presence.value })
    const update = (next: Presence) => {
      if (presence.value === next) return
      presence.value = next
      publish()
    }
    const activity = () => {
      if (document.hidden) return
      update('online')
      clearTimeout(away)
      away = setTimeout(() => update('away'), AWAY_AFTER)
    }
    const visibility = () => {
      if (document.hidden) update('away')
      else activity()
    }

    const events = ['mousedown', 'mousemove', 'keydown', 'scroll', 'touchstart']
    for (const event of events) window.addEventListener(event, activity, { passive: true })
    document.addEventListener('visibilitychange', visibility)
    presence.value = document.hidden ? 'away' : 'online'
    publish()
    activity()
    const pulse = setInterval(() => { if (!heartbeat.isPending.value) publish() }, HEARTBEAT)

    cleanup(() => {
      clearInterval(pulse)
      clearTimeout(away)
      for (const event of events) window.removeEventListener(event, activity)
      document.removeEventListener('visibilitychange', visibility)
      // The socket handles departed tabs. An offline write here would mark other open tabs offline.
    })
  }, { immediate: true })

  return presence
}
