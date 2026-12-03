import { mount } from '@vue/test-utils'
import { h, nextTick, ref, shallowRef } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import { createRealtime } from '@/realtime/adapter'
import { createRuntime, RuntimeKey } from '@/session/runtime'
import { useChatRealtime } from './useChatRealtime'

const connection = shallowRef<ReturnType<typeof createRealtime>>()
vi.mock('@/realtime/useWorkspaceRealtime', () => ({ useRealtimeConnection: () => connection }))

describe('chat realtime subscriptions', () => {
  it('disposes the previous channel and clears its streamed text on navigation', async () => {
    const listeners = new Map<string, (event: unknown) => void>()
    connection.value = createRealtime({
      subscribe(subscription, receive) {
        const key = `${subscription.topic} ${(subscription.params as { channelId?: string }).channelId}`
        listeners.set(key, receive)
        return () => { listeners.delete(key) }
      },
      onReconnect: () => () => undefined,
      disconnect: () => undefined,
    })

    const channel = ref('one')
    const user = ref('self')
    const view = mount({
      setup() {
        const { streams } = useChatRealtime(ref('workspace'), channel, user)
        return () => h('div', [...streams.value.values()].map(item => item.text).join(''))
      },
    }, { global: { provide: { [RuntimeKey as symbol]: createRuntime() } } })

    listeners.get('message.text.delta one')?.({
      id: 'event', invocation_id: 'invoke', run_id: 'run', channel_id: 'one',
      agent_id: 'agent', message_id: 'part', delta: 'First channel',
    })
    await nextTick()
    expect(view.text()).toBe('First channel')

    channel.value = 'two'
    await nextTick()
    expect(view.text()).toBe('')
    expect(listeners.has('message.text.delta one')).toBe(false)
    expect(listeners.has('message.text.delta two')).toBe(true)
    view.unmount()
    expect(listeners.size).toBe(0)
  })
})
