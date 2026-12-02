import type { components } from '@/api/schema'
import { shallowRef, watch, type Ref } from 'vue'
import { useRuntime } from '@/session/runtime'
import { useRealtimeConnection } from '@/realtime/useWorkspaceRealtime'
import { chatKeys } from './queries'
import { reduceStream, type StreamFrame, type StreamText } from './stream'

export function useChatRealtime(workspace: Ref<string | undefined>, channel: Ref<string | undefined>, user: Ref<string>) {
  const connection = useRealtimeConnection()
  const { queries } = useRuntime()
  const streams = shallowRef(new Map<string, StreamText>())
  const typing = shallowRef(new Set<string>())

  watch([connection, workspace], ([realtime, workspaceId], _, cleanup) => {
    if (!realtime || !workspaceId) return
    const participants = chatKeys.participants(workspaceId)
    const stop = realtime.subscribe('workspace.agent.status', { workspaceId }, event => {
      queries.setQueryData<components['schemas']['ChatParticipant'][]>(participants, rows =>
        rows?.map(row => row.id === event.id ? { ...row, status: event.status } : row),
      )
    })
    const reconnect = realtime.onReconnect(() => {
      void queries.invalidateQueries({ queryKey: participants })
      void queries.invalidateQueries({ queryKey: chatKeys.channels(workspaceId) })
    })
    cleanup(() => { stop(); reconnect() })
  }, { immediate: true })

  watch([connection, workspace, channel], ([realtime, workspaceId, channelId], _, cleanup) => {
    streams.value = new Map()
    typing.value = new Set()
    if (!realtime || !workspaceId || !channelId) return

    const scope = { channelId }
    const expire = new Map<string, number>()
    const invalidate = () => {
      void queries.invalidateQueries({ queryKey: chatKeys.messages(workspaceId, channelId) })
      void queries.invalidateQueries({ queryKey: chatKeys.channels(workspaceId) })
      void queries.invalidateQueries({ queryKey: chatKeys.tasks(workspaceId, channelId) })
      void queries.invalidateQueries({ queryKey: chatKeys.approvals(workspaceId, channelId) })
    }
    const receive = (frame: StreamFrame) => {
      if (frame.event.channel_id !== channelId) return
      streams.value = reduceStream(streams.value, frame, new Date().toISOString())
    }
    const typingState = (id: string, active: boolean) => {
      clearTimeout(expire.get(id))
      expire.delete(id)
      const next = new Set(typing.value)
      if (active) {
        next.add(id)
        expire.set(id, window.setTimeout(() => typingState(id, false), 5000))
      } else next.delete(id)
      typing.value = next
    }

    const stops = [
      realtime.subscribe('message.created', scope, invalidate),
      realtime.subscribe('message.updated', scope, invalidate),
      realtime.subscribe('message.deleted', scope, invalidate),
      realtime.subscribe('message.stream.start', scope, event => receive({ kind: 'start', event })),
      realtime.subscribe('message.text.start', scope, event => receive({ kind: 'text_start', event })),
      realtime.subscribe('message.text.delta', scope, event => receive({ kind: 'delta', event })),
      realtime.subscribe('message.text.end', scope, event => receive({ kind: 'text_end', event })),
      realtime.subscribe('message.stream.end', scope, event => receive({ kind: 'end', event })),
      realtime.subscribe('message.stream.failed', scope, event => receive({ kind: 'failed', event })),
      realtime.subscribe('channel.typing', scope, event => {
        if (event.channel_id === channelId && event.user_id !== user.value) typingState(event.user_id, event.is_typing)
      }),
      realtime.onReconnect(invalidate),
    ]
    cleanup(() => {
      for (const stop of stops) stop()
      for (const timer of expire.values()) clearTimeout(timer)
    })
  }, { immediate: true })

  return { streams, typing }
}
