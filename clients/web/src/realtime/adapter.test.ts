import { QueryClient } from '@tanstack/vue-query'
import { expect, it, vi } from 'vitest'
import { applyPresence, createRealtime, type RealtimeTransport } from './adapter'
import { invalidateResource, patchRecord } from './cache'

it('shares a subscription per workspace and leaves only after the last listener', () => {
    const stop = vi.fn()
    const transport: RealtimeTransport = { subscribe: vi.fn(() => stop), onReconnect: vi.fn(), disconnect: vi.fn() }
    const adapter = createRealtime(transport)
    const update = vi.fn()
    const other = vi.fn()
    const leave = adapter.subscribe('workspace.agent.status', { workspaceId: 'ws' }, update)
    const leaveOther = adapter.subscribe('workspace.agent.status', { workspaceId: 'ws' }, other)
    expect(transport.subscribe).toHaveBeenCalledExactlyOnceWith(
        { kind: 'private', channel: 'workspace.ws.agents', event: '.agent.status.updated' }, expect.any(Function),
        { topic: 'workspace.agent.status', params: { workspaceId: 'ws' } },
    )
    const receive = vi.mocked(transport.subscribe).mock.calls[0][1]
    receive({ id: 'agent', status: 'idle', current_task: null })
    expect(update).toHaveBeenCalledTimes(1)
    expect(other).toHaveBeenCalledTimes(1)
    leave()
    expect(stop).not.toHaveBeenCalled()
    receive({ id: 'agent', status: 'working', current_task: 'Writing' })
    expect(update).toHaveBeenCalledTimes(1)
    expect(other).toHaveBeenCalledTimes(2)
    leaveOther()
    expect(stop).toHaveBeenCalledTimes(1)
    adapter.disconnect()
    expect(transport.disconnect).toHaveBeenCalledOnce()
})

it('patches one cached roster, and invalidates that workspace on reconnect', async () => {
    const queries = new QueryClient()
    const key = ['workspace', 'one', 'agents']
    const otherKey = ['workspace', 'two', 'agents']
    const original = [{ id: 'agent', status: 'idle' }]
    queries.setQueryData(key, original)
    queries.setQueryData(otherKey, original)
    const handlers = new Set<() => void>()
    const realtime = createRealtime({
        subscribe: () => () => {},
        onReconnect: callback => { handlers.add(callback); return () => handlers.delete(callback) },
        disconnect() {},
    })
    realtime.onReconnect(() => { void invalidateResource(queries, key) })
    patchRecord<(typeof original)[number]>(queries, key, 'agent', { status: 'working' })
    expect(queries.getQueryData(key)).toEqual([{ id: 'agent', status: 'working' }])
    expect(queries.getQueryData(otherKey)).toEqual(original)
    handlers.forEach(handler => handler())
    expect(queries.getQueryState(key)?.isInvalidated).toBe(true)
    expect(queries.getQueryState(otherKey)?.isInvalidated).toBe(false)
})

it('replaces the presence snapshot and removes members that leave', () => {
    const joined = applyPresence(new Map(), { type: 'joined', member: { id: 'one' } })
    const refreshed = applyPresence(joined, { type: 'snapshot', members: [{ id: 'two' }] })
    expect([...refreshed.keys()]).toEqual(['two'])
    expect(applyPresence(refreshed, { type: 'left', id: 'two' }).size).toBe(0)
})
