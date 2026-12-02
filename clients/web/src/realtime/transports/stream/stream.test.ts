import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import clientExamples from '../../../../../../tests/conformance/stream/examples/client.json'
import serverExamples from '../../../../../../tests/conformance/stream/examples/server.json'
import pageExamples from '../../../../../../tests/conformance/stream/examples/event-page.json'
import { createRealtime } from '../../adapter'
import { connectRealtime } from '..'
import { createStreamTransport } from '.'
import { projectTopicPayload, wireTopic } from './topics'
import { isEventPage, parseFrame, protocol, wsProtocol, type Command, type EphemeralFrame, type ServerFrame, type Update } from './wire'

const frames = serverExamples.map(frame => parseFrame(JSON.stringify(frame)).frame)

function example<T extends ServerFrame['type']>(type: T) {
    return frames.find((frame): frame is Extract<ServerFrame, { type: T }> => frame.type === type)!
}

function update(kind: Update['kind']) {
    return frames.find((frame): frame is EphemeralFrame => frame.type === 'ephemeral' && frame.update.kind === kind)!
}

const hello = example('hello')
const fence = example('subscribed').through!
const originalEvent = example('event')
const checkpoint = example('checkpoint')
const resumeFence = checkpoint.cursor
const cursor = (position: string) => fence.slice(0, -position.length) + position
const subscribeFrame = (subscription_id: string, through?: string) => ({ type: 'subscribed', subscription_id, through })

class FakeSocket {
    static all: FakeSocket[] = []
    protocol = wsProtocol
    onopen?: () => void
    onclose?: () => void
    onerror?: () => void
    onmessage?: (event: { data: unknown }) => void
    commands: Command[] = []
    closed = false

    constructor(readonly url: URL, readonly offered: string) {
        FakeSocket.all.push(this)
    }

    send(data: string) { this.commands.push(JSON.parse(data) as Command) }
    close() { this.closed = true }
    frame(frame: unknown) { this.onmessage?.({ data: JSON.stringify(frame) }) }
    start() { this.onopen?.(); this.frame(hello) }
}

class FakeSource {
    static all: FakeSource[] = []
    onerror?: () => void
    frames?: (event: { data: string }) => void
    closed = false

    constructor(readonly url: URL) { FakeSource.all.push(this) }
    addEventListener(name: string, handler: (event: { data: string }) => void) {
        expect(name).toBe('oc_stream')
        this.frames = handler
    }
    close() { this.closed = true }
    frame(frame: unknown) { this.frames?.({ data: JSON.stringify(frame) }) }
}

const options = { workspaceId: 'ws-1' }
const config = { driver: 'stream', url: '/api/v1/workspaces/' } as const
const socket = () => FakeSocket.all.at(-1)!
const browser = () => createRealtime(createStreamTransport(config, options))
const fetchSpy = vi.fn<typeof fetch>()
let dispose: (() => void) | undefined
const settle = async () => { await vi.advanceTimersByTimeAsync(0) }
const retry = async () => { await vi.advanceTimersByTimeAsync(1000) }

function deferredResponse() {
    let resolve!: (response: Response) => void
    const promise = new Promise<Response>(done => { resolve = done })
    return { resolve, promise }
}

function listenToTask(realtime: ReturnType<typeof browser>, handler = vi.fn()) {
    dispose = realtime.disconnect
    const stop = realtime.subscribe('task.updated', { taskId: 'task-1' }, handler)
    return { stop, handler }
}

function taskEvent(position: string, id: string, subscription_id = 'lane-1') {
    return {
        ...originalEvent, subscription_id, cursor: cursor(position),
        event: {
            ...originalEvent.event, id, type: 'task.updated',
            payload: { task: { id: 'task-1', title: id, status: 'running', parent_task_id: null } },
        },
    }
}

beforeEach(() => {
    vi.useFakeTimers()
    vi.spyOn(Math, 'random').mockReturnValue(0)
    vi.stubGlobal('WebSocket', FakeSocket)
    vi.stubGlobal('EventSource', FakeSource)
    vi.stubGlobal('fetch', fetchSpy)
    fetchSpy.mockReset()
    FakeSocket.all = []
    FakeSource.all = []
})

afterEach(() => {
    dispose?.()
    dispose = undefined
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    vi.useRealTimers()
})

describe('stream contract', () => {
    it('parses every example and accepts additive optional server fields', () => {
        for (const frame of serverExamples) {
            const json = JSON.stringify({ ...frame, extra: true })
            expect(parseFrame(json).frame).toEqual({ ...frame, extra: true })
        }
        for (const page of pageExamples) expect(isEventPage(page)).toBe(true)
    })

    it('rejects invalid variants, binary data and oversized UTF-8 frames', () => {
        for (const input of [
            ']', new Uint8Array(1), '{}', '{"type":"new_frame"}',
            JSON.stringify({ ...hello, heartbeat_timeout_ms: 0 }),
            JSON.stringify({ ...checkpoint, cursor: 'v1.invalid' }),
            JSON.stringify({ ...checkpoint, subscription_id: 'lane\n' }),
            JSON.stringify({ ...originalEvent, event: { ...originalEvent.event, actor: { type: 'admin' } } }),
            JSON.stringify({ ...originalEvent, event: { ...originalEvent.event, occurred_at: '2026-02-30T00:00:00Z' } }),
            JSON.stringify({ ...example('ephemeral'), seq: 0 }),
            JSON.stringify({ ...example('ephemeral'), update: { kind: 'text_delta', segment_id: 'answer' } }),
            JSON.stringify({ ...example('error'), action: 'none' }),
            JSON.stringify({ ...hello, extra: '😀'.repeat(16_384) }),
        ]) expect(() => parseFrame(input)).toThrow()
        expect(isEventPage({ ...pageExamples[0], meta: { ...pageExamples[0].meta, prev_cursor: fence } })).toBe(false)
    })

    it('encodes all protocol selectors from the typed topic vocabulary', () => {
        const params = {
            'chat.message.created': [{ channelId: 'general' }],
            'chat.reply.stream': [{ channelId: 'general' }],
            'chat.typing': [{ channelId: 'general' }],
            'workspace.presence': [{}],
            'task.updated': [{}, { taskId: 'task-1' }],
            'agent.status.updated': [{}],
            'approval.updated': [{}, { approvalId: 'approval-1' }],
            'notification.created': [{}],
            'object.changed': [{}],
            'run.updated': [{ runId: 'run-4' }],
            'change_set.updated': [{ changeSetId: 'change-1' }],
            'computer.frame': [{ computerId: 'computer-1' }],
            'workspace.event': [{ eventType: 'drive.file.changed' }],
        }
        for (const item of clientExamples) {
            if (item.type !== 'subscribe' || !item.topic) continue
            const name = item.topic.name as keyof typeof params
            expect(params[name].map(selectors => wireTopic(name, selectors))).toContainEqual(item.topic)
        }
    })
})

it('adapts area topic aliases to the same wire lanes and callback shapes', () => {
    const scope = { channelId: 'general' }
    expect(wireTopic('message.text.delta', scope)).toEqual(wireTopic('message.stream.start', scope))
    expect(wireTopic('message.created', scope)).toEqual(wireTopic('chat.message.created', scope))
    expect(wireTopic('workspace.approval.updated', {})).toEqual(wireTopic('approval.updated', {}))
    const receive = vi.fn()
    const refresh = vi.fn()
    projectTopicPayload('message.created', scope, '.message.created', originalEvent.event, receive, refresh)
    expect(receive).toHaveBeenLastCalledWith({ channel_id: 'general', message_id: 'message-17' })
    projectTopicPayload('message.text.delta', scope, '.message.text.delta', {
        ...update('text_delta').update, stream_id: 'preview-91', seq: 4, run_id: 'run-4', agent_id: 'agent-3',
    }, receive, refresh)
    expect(receive).toHaveBeenLastCalledWith({
        id: 'preview-91-4', invocation_id: 'preview-91', run_id: 'run-4', channel_id: 'general',
        agent_id: 'agent-3', message_id: 'answer-1', delta: 'Here is the draft.',
    })
    expect(refresh).not.toHaveBeenCalled()
})

it('selects Stream from client config, waits for hello and delivers to typed SPA handlers', async () => {
    const realtime = await connectRealtime(config, options)
    dispose = realtime.disconnect
    const update = vi.fn()
    const another = vi.fn()
    const leave = realtime.subscribe('workspace.agent.status', { workspaceId: 'ws-1' }, update)
    const leaveAnother = realtime.subscribe('workspace.agent.status', { workspaceId: 'ws-1' }, another)
    const wire = socket()
    expect(wire.offered).toBe(wsProtocol)
    expect(wire.url.pathname).toBe('/api/v1/workspaces/ws-1/stream')
    expect(wire.commands).toEqual([])

    wire.start()
    expect(wire.commands).toEqual([{ type: 'subscribe', subscription_id: 'lane-1', topic: { name: 'agent.status.updated' } }])
    wire.frame(subscribeFrame('lane-1', fence))
    const event = {
        ...originalEvent, subscription_id: 'lane-1',
        event: { ...originalEvent.event, type: 'agent.status.updated', payload: { id: 'agent-3', status: 'working', current_task: 'Writing' } },
    }
    wire.frame(event)
    wire.frame(event)
    expect(update).toHaveBeenCalledExactlyOnceWith({ id: 'agent-3', status: 'working', current_task: 'Writing' })
    expect(another).toHaveBeenCalledTimes(1)
    leave()
    expect(wire.commands).toHaveLength(1)
    leaveAnother()
    expect(wire.commands.at(-1)).toEqual({ type: 'unsubscribe', subscription_id: 'lane-1' })
    wire.frame({ type: 'unsubscribed', subscription_id: 'lane-1' })
    expect(wire.closed).toBe(false)
})

it('replays through the new fence across an empty page, then drains buffered live events and checkpoints', async () => {
    const { handler } = listenToTask(browser())
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().onclose?.()
    await retry()
    socket().start()
    expect(socket().commands[0]).toEqual({
        type: 'subscribe', subscription_id: 'lane-1', topic: { name: 'task.updated', task_id: 'task-1' }, after: fence,
    })

    const pending = deferredResponse()
    fetchSpy.mockReturnValueOnce(pending.promise)
    fetchSpy.mockResolvedValueOnce(Response.json({
        data: [{ cursor: cursor('13'), event: taskEvent('13', 'replay').event }],
        meta: pageExamples[0].meta,
    }))
    socket().frame(subscribeFrame('lane-1', resumeFence))
    socket().frame(taskEvent('15', 'live'))
    socket().frame({ ...checkpoint, subscription_id: 'lane-1', cursor: cursor('17') })
    expect(handler).not.toHaveBeenCalled()
    pending.resolve(Response.json(pageExamples[2]))
    await settle()

    const query = fetchSpy.mock.calls[0][0] as URL
    expect(query.pathname).toBe('/api/v1/workspaces/ws-1/events')
    expect(JSON.parse(query.searchParams.get('topic')!)).toEqual({ name: 'task.updated', task_id: 'task-1' })
    expect(query.searchParams.get('after')).toBe(fence)
    expect(query.searchParams.get('through')).toBe(resumeFence)
    expect((fetchSpy.mock.calls[1][0] as URL).searchParams.get('after')).toBe(cursor('12'))
    expect(handler.mock.calls.map(([event]) => event.task.title)).toEqual(['replay', 'live'])

    socket().onclose?.()
    await retry()
    socket().start()
    expect(socket().commands[0]).toMatchObject({ after: cursor('17') })
})

it('resumes from the last applied position after an ordering gap or a throwing handler', async () => {
    const realtime = browser()
    const handler = vi.fn()
    listenToTask(realtime, handler)
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().frame(taskEvent('14', 'applied'))
    socket().frame(taskEvent('12', 'out-of-order'))
    expect(socket().closed).toBe(true)
    expect(handler).toHaveBeenCalledTimes(1)
    await retry()
    socket().start()
    expect(socket().commands[0]).toMatchObject({ after: cursor('14') })

    socket().frame(subscribeFrame('lane-1', cursor('14')))
    expect(fetchSpy).not.toHaveBeenCalled()
    handler.mockImplementationOnce(() => { throw new Error('test handler error') })
    socket().frame(taskEvent('16', 'retry-me'))
    await retry()
    socket().start()
    expect(socket().commands[0]).toMatchObject({ after: cursor('14') })
})

it('rejects a malformed replay fence before applying events and reconnects', async () => {
    const { handler } = listenToTask(browser())
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().onclose?.()
    await retry()
    socket().start()
    fetchSpy.mockResolvedValueOnce(Response.json({
        data: [{ cursor: cursor('12'), event: taskEvent('12', 'wrong-fence').event }],
        meta: { ...pageExamples[0].meta, through: cursor('99') },
    }))
    socket().frame(subscribeFrame('lane-1', resumeFence))
    await settle()
    expect(handler).not.toHaveBeenCalled()
    expect(socket().closed).toBe(true)
    await retry()
    socket().start()
    expect(socket().commands[0]).toMatchObject({ after: fence })
})

it('resnapshots after the cursor-expired frame while preserving other lanes', async () => {
    const realtime = browser()
    listenToTask(realtime)
    const refresh = vi.fn()
    realtime.onReconnect(refresh)
    const presence = vi.fn()
    realtime.subscribe('workspace.presence', { workspaceId: 'ws-1' }, presence)
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().frame(subscribeFrame('lane-2'))
    await settle()
    refresh.mockClear()
    socket().frame({ ...example('error'), subscription_id: 'lane-1' })
    expect(socket().commands.at(-1)).toEqual({
        type: 'subscribe', topic: { name: 'task.updated', task_id: 'task-1' }, subscription_id: 'lane-3',
    })
    expect(refresh).not.toHaveBeenCalled()
    socket().frame(subscribeFrame('lane-3', resumeFence))
    socket().frame({ ...update('presence_snapshot'), subscription_id: 'lane-2' })
    await settle()
    expect(refresh).toHaveBeenCalledOnce()
    expect(presence).toHaveBeenCalledExactlyOnceWith({ type: 'snapshot', members: [{ id: 'user-9', name: 'Rina', presence: 'online' }] })
    expect(socket().closed).toBe(false)
})

it('unsubscribes the live lane after an HTTP 410 races replay, then starts fresh at a new fence', async () => {
    const realtime = browser()
    listenToTask(realtime)
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().onclose?.()
    await retry()
    socket().start()
    fetchSpy.mockResolvedValueOnce(Response.json({ code: 'cursor_expired', message: 'The cursor expired.' }, { status: 410 }))
    socket().frame(subscribeFrame('lane-1', resumeFence))
    await settle()
    expect(socket().commands.at(-1)).toEqual({ type: 'unsubscribe', subscription_id: 'lane-1' })
    socket().frame({ type: 'unsubscribed', subscription_id: 'lane-1' })
    expect(socket().commands.at(-1)).toEqual({
        type: 'subscribe', topic: { name: 'task.updated', task_id: 'task-1' }, subscription_id: 'lane-2',
    })
})

it('uses SSE on upgrade failure, serializes control POSTs with CSRF and retires the old command URL', async () => {
    const transport = createStreamTransport(config, {
        ...options,
        platform: { credentials: 'cookie', readCookies: () => 'XSRF-TOKEN=rotate%2Bme' },
    })
    const realtime = createRealtime(transport)
    listenToTask(realtime)
    socket().onerror?.()
    await retry()
    const first = FakeSource.all[0]
    expect(first.url.pathname).toBe('/api/v1/workspaces/ws-1/stream')
    expect(first.url.searchParams.get('protocol')).toBe(protocol)

    const pending = deferredResponse()
    fetchSpy.mockReturnValueOnce(pending.promise)
    fetchSpy.mockResolvedValue(new Response(null, { status: 202 }))
    first.frame(hello)
    first.frame(subscribeFrame('lane-1', fence))
    first.frame(example('ping'))
    expect(fetchSpy).toHaveBeenCalledTimes(1)
    const [url, request] = fetchSpy.mock.calls[0]
    expect((url as URL).pathname).toBe('/api/v1/workspaces/ws-1/stream/conn-1/commands')
    expect((url as URL).search).toBe('')
    expect(request).toMatchObject({ method: 'POST', credentials: 'same-origin' })
    expect(new Headers(request?.headers).get('X-XSRF-TOKEN')).toBe('rotate+me')
    pending.resolve(new Response(null, { status: 202 }))
    await settle()
    expect(JSON.parse(fetchSpy.mock.calls[1][1]?.body as string)).toEqual(clientExamples.find(item => item.type === 'pong'))
    first.onerror?.()
    expect(first.closed).toBe(true)
    await retry()
    const second = FakeSource.all[1]
    first.frame(example('ping'))
    expect(fetchSpy).toHaveBeenCalledTimes(2)
    second.frame({ ...hello, connection_id: 'conn-2' })
    expect((fetchSpy.mock.calls[2][0] as URL).pathname).toContain('/conn-2/commands')
    expect(JSON.parse(fetchSpy.mock.calls[2][1]?.body as string)).toMatchObject({ after: fence })
})

it('answers heartbeat pings, and reconnects on silence or an explicit gap', async () => {
    const { handler } = listenToTask(browser())
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().frame(example('ping'))
    expect(socket().commands.at(-1)).toEqual({ type: 'pong', nonce: 'ping-1' })
    await vi.advanceTimersByTimeAsync(30_000)
    expect(socket().closed).toBe(true)
    await retry()
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().frame({ ...example('error'), code: 'gap', action: 'reconnect', subscription_id: 'lane-1' })
    expect(socket().closed).toBe(true)
    expect(handler).not.toHaveBeenCalled()
})

it('refreshes credentials before resuming after an unauthorized error', async () => {
    const refreshCredentials = vi.fn().mockResolvedValue(true)
    listenToTask(createRealtime(createStreamTransport(config, { ...options, refreshCredentials })))
    socket().start()
    socket().frame(subscribeFrame('lane-1', fence))
    socket().frame({ ...example('error'), code: 'unauthorized', action: 'refresh_credentials', subscription_id: undefined })
    expect(socket().closed).toBe(true)
    await retry()
    socket().start()
    expect(refreshCredentials).toHaveBeenCalledOnce()
    expect(socket().commands[0]).toMatchObject({ after: fence })
})

it('assembles paged presence atomically, resubscribes on a sequence gap and clears on disconnect', () => {
    const realtime = browser()
    dispose = realtime.disconnect
    const presence = vi.fn()
    realtime.subscribe('workspace.presence', { workspaceId: 'ws-1' }, presence)
    const wire = socket()
    wire.start()
    wire.frame(subscribeFrame('lane-1'))
    const snapshot = update('presence_snapshot')
    wire.frame({ ...snapshot, subscription_id: 'lane-1', update: { ...snapshot.update, complete: false } })
    expect(presence).not.toHaveBeenCalled()
    wire.frame({ ...snapshot, subscription_id: 'lane-1', seq: 2, update: { ...snapshot.update, members: [] } })
    expect(presence).toHaveBeenCalledExactlyOnceWith({ type: 'snapshot', members: [{ id: 'user-9', name: 'Rina', presence: 'online' }] })
    wire.frame({ ...update('presence_upsert'), subscription_id: 'lane-1', seq: 4 })
    expect(presence).toHaveBeenLastCalledWith({ type: 'snapshot', members: [] })
    expect(wire.commands.at(-1)).toEqual({ type: 'unsubscribe', subscription_id: 'lane-1' })
    wire.frame({ type: 'unsubscribed', subscription_id: 'lane-1' })
    expect(wire.commands.at(-1)).toMatchObject({ type: 'subscribe', subscription_id: 'lane-2' })
})

it('rejects one forbidden subscription without restarting the healthy connection', () => {
    const onError = vi.fn()
    const realtime = createRealtime(createStreamTransport(config, { ...options, onError }))
    const { handler } = listenToTask(realtime)
    const agents = vi.fn()
    realtime.subscribe('workspace.agent.status', { workspaceId: 'ws-1' }, agents)
    const wire = socket()
    wire.start()
    wire.frame(subscribeFrame('lane-2', fence))
    wire.frame({ ...example('error'), code: 'forbidden', action: 'none', subscription_id: 'lane-1' })
    wire.frame({
        ...originalEvent, subscription_id: 'lane-2',
        event: { ...originalEvent.event, type: 'agent.status.updated', payload: { id: 'agent-3', status: null, current_task: null } },
    })
    expect(wire.closed).toBe(false)
    expect(handler).not.toHaveBeenCalled()
    expect(agents).toHaveBeenCalledExactlyOnceWith({ id: 'agent-3', status: null, current_task: null })
    expect(onError).toHaveBeenCalledOnce()
})

it('closes SSE if a queued pong misses its deadline behind an outstanding command', async () => {
    listenToTask(createRealtime(createStreamTransport(config, {
        ...options,
        platform: { credentials: 'cookie', readCookies: () => 'XSRF-TOKEN=fixture' },
    })))
    socket().onerror?.()
    await retry()
    fetchSpy.mockReturnValueOnce(deferredResponse().promise)
    const source = FakeSource.all[0]
    source.frame({ ...hello, heartbeat_timeout_ms: 15 })
    source.frame(example('ping'))
    await vi.advanceTimersByTimeAsync(15)
    expect(source.closed).toBe(true)
    expect(fetchSpy.mock.calls[0][1]?.signal?.aborted).toBe(true)
    expect(fetchSpy).toHaveBeenCalledTimes(1)
})

it('projects durable agent snapshot invalidations to the same cache topic as Reverb', () => {
    const receive = vi.fn()
    const refresh = vi.fn()
    const params = { workspaceId: 'ws-1' }
    expect(wireTopic('workspace.agent.updated', params)).toEqual({ name: 'workspace.event', event_type: 'agent.updated' })
    projectTopicPayload(
        'workspace.agent.updated', params, '.agent.updated',
        { ...originalEvent.event, type: 'agent.updated', payload: { id: 'agent-3' } }, receive, refresh,
    )
    expect(receive).toHaveBeenCalledExactlyOnceWith({ id: 'agent-3' })
    expect(refresh).not.toHaveBeenCalled()
})
