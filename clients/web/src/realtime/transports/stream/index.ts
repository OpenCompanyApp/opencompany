import { ApiError } from '@/api/errors'
import { browserPlatform } from '@/api/platform'
import type { components } from '@/api/schema'
import type { RealtimeTransport } from '../../adapter'
import type { RealtimeContext } from '..'
import { createEphemeralLane } from './ephemeral'
import { readReplay, streamHttp } from './http'
import { deliverEvent, isDurable, projectTopicPayload, wireTopic } from './topics'
import {
    isEventPage, isId, parseFrame, protocol, sameGeneration, utf8, wsProtocol,
    type Command, type DurableFrame, type Envelope, type ErrorFrame, type ServerFrame, type WireTopic,
} from './wire'

type Config = Extract<NonNullable<components['schemas']['ClientConfig']['realtime']>, { driver: 'stream' }>
type Timer = ReturnType<typeof setTimeout>
type Mode = 'ws' | 'sse'

interface Subscription {
    key: string
    listeners: Set<(event: unknown) => void>
    topic: WireTopic
    receive: (event: unknown) => void
    cursor?: string
    seen: Map<string, string>
    lane?: Lane
}

interface Lane {
    id: string
    subscription: Subscription
    phase: 'queued' | 'pending' | 'active' | 'closing'
    timeout?: Timer
    volatile?: ReturnType<typeof createEphemeralLane>
    replay?: { fence: string; frames: DurableFrame[]; bytes: number; abort: AbortController }
}

interface QueuedCommand {
    body: string
    deadline?: number
    pongTimer?: Timer
    lane?: Lane
}

interface Connection {
    mode: Mode
    abort: AbortController
    started: number
    hello?: Extract<ServerFrame, { type: 'hello' }>
    wire?: WebSocket | EventSource
    lanes: Map<string, Lane>
    nextLane: number
    watchdog?: Timer
    queueTimer?: Timer
    sending: boolean
    commands: QueuedCommand[]
    pongTimers: Set<Timer>
    tokens: number
    refilled: number
    bufferedBytes: number
    bufferedFrames: number
}

const handshakeTimeout = 30_000
const commandTimeout = 10_000
const maxSubscriptions = 128
const maxQueuedFrames = 256
const maxQueuedBytes = 1024 * 1024
const defaultPageSize = 25

/**
 * One connection per mounted workspace and credential context. The desired
 * subscriptions and applied progress outlive a failed wire. IDs, outstanding
 * commands, pending replay and ephemeral state belong to that wire alone.
 */
export function createStreamTransport(
    config: Config,
    { workspaceId, platform = browserPlatform, refreshCredentials, onError }: RealtimeContext,
): RealtimeTransport {
    if (platform.credentials !== 'cookie') throw new Error('The browser stream requires cookie credentials.')
    if (!isId(workspaceId)) throw new Error('Invalid stream workspace ID.')

    const origin = window.location.origin
    const apiBase = new URL(platform.apiBaseUrl ?? '/api/v1', origin)
    const base = new URL(config.url, apiBase.origin)
    // Browser credentials and the CSRF header are only sent to this installation.
    if (base.origin !== origin || apiBase.origin !== origin || base.username || base.password
        || apiBase.username || apiBase.password || !['http:', 'https:'].includes(base.protocol)
        || base.search || base.hash || apiBase.search || apiBase.hash) {
        throw new Error('Invalid cookie-authenticated stream URL.')
    }
    const workspace = base.pathname.replace(/\/+$/, '') + '/' + encodeURIComponent(workspaceId)
    const streamUrl = new URL(base)
    streamUrl.pathname = workspace + '/stream'
    const eventsUrl = new URL(base)
    eventsUrl.pathname = workspace + '/events'
    const http = streamHttp(platform, apiBase)
    const subscriptions = new Map<string, Subscription>()
    const terminalRuns = new Set<string>()
    const refreshHandlers = new Set<() => void>()
    let connection: Connection | undefined
    let retry: Timer | undefined
    let failures = 0
    let mode: Mode = 'ws'
    let disposed = false
    let paused = false
    let clearing = false
    let connectedBefore = false
    let refreshQueued = false

    /** Existing subscribers refresh their own query snapshots at a fresh fence or after recovery. */
    function refresh() {
        if (refreshQueued) return
        refreshQueued = true
        queueMicrotask(() => {
            refreshQueued = false
            if (disposed || !connection?.hello) return
            for (const handler of refreshHandlers) {
                try { handler() } catch { onError?.(new Error('A realtime snapshot could not be refreshed.')) }
            }
        })
    }

    function close(link: Connection) {
        // Retire before calling close, aborting HTTP or notifying volatile handlers.
        // Old callbacks must never operate on the next wire's connection ID.
        connection = undefined
        clearing = true
        clearTimeout(link.watchdog)
        clearTimeout(link.queueTimer)
        link.abort.abort()
        for (const timer of link.pongTimers) clearTimeout(timer)
        link.pongTimers.clear()
        link.wire?.close()
        for (const lane of link.lanes.values()) {
            lane.subscription.lane = undefined
            clearTimeout(lane.timeout)
            lane.replay?.abort.abort()
            try { lane.volatile?.clear() } catch { onError?.(new Error('A realtime update handler failed.')) }
        }
        link.lanes.clear()
        link.commands.length = 0
        clearing = false
    }

    function scheduleRetry() {
        if (disposed || paused || !subscriptions.size) return
        const cap = Math.min(15_000, 500 * 2 ** Math.min(failures++, 5))
        retry = setTimeout(() => {
            retry = undefined
            open()
        }, cap * (0.5 + Math.random() * 0.5))
    }

    function recover(link: Connection, fallback = false) {
        if (connection !== link) return
        if (fallback) mode = 'sse'
        if (link.hello && Date.now() - link.started >= 30_000) failures = 0
        close(link)
        scheduleRetry()
    }

    function authenticate(link: Connection) {
        paused = true
        close(link)
        // The session owner verifies that the refreshed credentials still
        // resolve to the original account before allowing any subscriptions.
        if (!refreshCredentials) {
            onError?.(new Error('Realtime credentials have expired.'))
            return
        }
        void Promise.resolve().then(refreshCredentials).then(valid => {
            if (disposed || !valid) return
            paused = false
            scheduleRetry()
        }).catch(() => {
            if (!disposed) onError?.(new Error('Realtime credentials could not be refreshed.'))
        })
    }

    function armWatchdog(link: Connection) {
        clearTimeout(link.watchdog)
        const hello = link.hello
        const wait = hello ? hello.heartbeat_interval_ms + hello.heartbeat_timeout_ms : handshakeTimeout
        link.watchdog = setTimeout(() => recover(link, !hello && link.mode === 'ws'), Math.min(wait, 0x7fffffff))
    }

    function open() {
        if (disposed || paused || clearing || connection || retry !== undefined || !subscriptions.size) return
        const link: Connection = {
            mode, started: Date.now(), abort: new AbortController(), lanes: new Map(), nextLane: 0,
            sending: false, commands: [], pongTimers: new Set(), tokens: 40, refilled: Date.now(), bufferedBytes: 0, bufferedFrames: 0,
        }
        connection = link
        const lost = () => recover(link, !link.hello && link.mode === 'ws')
        try {
            const url = new URL(streamUrl)
            if (mode === 'ws') {
                url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
                const socket = new WebSocket(url, wsProtocol)
                link.wire = socket
                socket.onopen = () => { if (socket.protocol !== wsProtocol) lost() }
                socket.onmessage = event => receive(link, event.data)
                socket.onclose = lost
                socket.onerror = lost
            } else {
                url.searchParams.set('protocol', protocol)
                const source = new EventSource(url)
                link.wire = source
                source.addEventListener('oc_stream', event => receive(link, event.data))
                // EventSource's implicit retry would change the control URL.
                // Own the retry so POSTs from the previous hello are abandoned.
                source.onerror = lost
            }
            armWatchdog(link)
        } catch {
            lost()
        }
    }

    function install(link: Connection, subscription: Subscription) {
        if (connection !== link || !link.hello || subscription.lane || link.lanes.size >= maxSubscriptions) return
        const lane: Lane = { id: `lane-${++link.nextLane}`, subscription, phase: 'queued' }
        subscription.lane = lane
        link.lanes.set(lane.id, lane)
        command(link, {
            type: 'subscribe', subscription_id: lane.id, topic: subscription.topic,
            ...(subscription.cursor === undefined ? {} : { after: subscription.cursor }),
        }, lane)
    }

    function installWaiting(link: Connection) {
        for (const subscription of subscriptions.values()) install(link, subscription)
    }

    function release(link: Connection, lane: Lane) {
        clearTimeout(lane.timeout)
        if (lane.replay) {
            lane.replay.abort.abort()
            link.bufferedBytes -= lane.replay.bytes
            link.bufferedFrames -= lane.replay.frames.length
            lane.replay = undefined
        }
        if (lane.subscription.lane === lane) lane.subscription.lane = undefined
        link.lanes.delete(lane.id)
        lane.volatile?.clear()
        lane.volatile = undefined
    }

    function leave(link: Connection, lane: Lane) {
        if (lane.phase === 'queued') {
            release(link, lane)
            installWaiting(link)
        } else if (lane.phase !== 'closing') {
            clearTimeout(lane.timeout)
            lane.phase = 'closing'
            lane.replay?.abort.abort()
            lane.volatile?.clear()
            lane.volatile = undefined
            command(link, { type: 'unsubscribe', subscription_id: lane.id }, lane)
        }
    }

    function reset(link: Connection, lane: Lane) {
        const { subscription } = lane
        subscription.cursor = undefined
        subscription.seen.clear()
        release(link, lane)
        installWaiting(link)
    }

    function command(link: Connection, data: Command, lane?: Lane) {
        const body = JSON.stringify(data)
        if (utf8.encode(body).byteLength > 8 * 1024 || link.commands.length >= maxQueuedFrames) return recover(link)
        if (data.type === 'pong') {
            // Unrelated lane commands may wait. A pong must make its deadline
            // and cannot bypass a POST already in flight.
            const timeout = link.hello!.heartbeat_timeout_ms
            const pongTimer = setTimeout(() => recover(link), Math.min(timeout, 0x7fffffff))
            link.pongTimers.add(pongTimer)
            link.commands.unshift({ body, deadline: Date.now() + timeout, pongTimer })
        } else link.commands.push({ body, lane })
        pump(link)
    }

    function pongSent(link: Connection, item: QueuedCommand) {
        if (item.pongTimer === undefined) return
        clearTimeout(item.pongTimer)
        link.pongTimers.delete(item.pongTimer)
    }

    function pump(link: Connection) {
        if (connection !== link || link.sending || !link.hello) return
        clearTimeout(link.queueTimer)
        while (link.commands.length) {
            const item = link.commands[0]
            if (item.lane && !link.lanes.has(item.lane.id)) {
                link.commands.shift()
                continue
            }
            const now = Date.now()
            link.tokens = Math.min(40, link.tokens + (now - link.refilled) / 50)
            link.refilled = now
            const delay = Math.max(0, Math.ceil((1 - link.tokens) * 50))
            if (item.deadline !== undefined && now + delay >= item.deadline) return recover(link)
            if (delay > 0) {
                link.queueTimer = setTimeout(() => pump(link), delay)
                return
            }

            link.tokens -= 1
            link.commands.shift()
            const lane = item.lane
            if (lane) {
                if (lane.phase === 'queued') lane.phase = 'pending'
                lane.timeout = setTimeout(() => recover(link), commandTimeout)
            }
            if (link.mode === 'sse') {
                const url = new URL(streamUrl)
                url.pathname += `/${link.hello.connection_id}/commands`
                link.sending = true
                const wait = item.deadline === undefined ? commandTimeout : Math.min(commandTimeout, item.deadline - now)
                const timeout = setTimeout(() => recover(link), wait)
                void http.request(url, link.abort.signal, item.body).then(response => {
                    if (response.status !== 202) throw new Error('Invalid stream command response.')
                    pongSent(link, item)
                }).catch(async error => {
                    if (connection !== link) return
                    if (error instanceof ApiError && error.status === 401) return authenticate(link)
                    if (error instanceof ApiError && error.status === 419) {
                        try { await http.refreshCsrf(link.abort.signal) } catch (reason) {
                            if (connection === link && reason instanceof ApiError && reason.status === 401) return authenticate(link)
                        }
                    }
                    // If acceptance is uncertain, replay from the applied cursor
                    // on a new connection. Never retransmit on this control URL.
                    recover(link)
                }).finally(() => {
                    clearTimeout(timeout)
                    link.sending = false
                    pump(link)
                })
                return
            }
            try {
                const socket = link.wire as WebSocket
                if (socket.bufferedAmount > maxQueuedBytes) return recover(link)
                socket.send(item.body)
                pongSent(link, item)
            } catch {
                return recover(link)
            }
        }
    }

    function acceptCursor(previous: string, next: string, equal = false) {
        if (!sameGeneration(previous, next) || next < previous || (!equal && next === previous)) {
            throw new Error('Invalid stream cursor order.')
        }
    }

    /** Apply first, then commit the cursor. A throwing handler leaves the event eligible for replay. */
    function applyDurable(link: Connection, lane: Lane, frame: DurableFrame) {
        const { subscription } = lane
        const cursor = subscription.cursor!
        if (frame.type === 'event') {
            if (frame.event.workspace_id !== workspaceId
                || (subscription.topic.name === 'workspace.event' && subscription.topic.event_type !== frame.event.type)) {
                throw new Error('Stream event has the wrong scope.')
            }
            if (subscription.seen.get(frame.event.id) === frame.cursor) return
            if (subscription.seen.has(frame.event.id)) throw new Error('Conflicting stream event ID.')
            acceptCursor(cursor, frame.cursor)
            const { event } = frame
            deliverEvent(subscription.topic, event, subscription.receive, refresh)
            reconcilePreviews(link, event)
            subscription.seen.set(event.id, frame.cursor)
            if (subscription.seen.size > maxQueuedFrames) subscription.seen.delete(subscription.seen.keys().next().value!)
        } else acceptCursor(cursor, frame.cursor, true)
        subscription.cursor = frame.cursor
    }

    function reconcilePreviews(link: Connection, event: Envelope) {
        if (!event.run_id || !['message.posted', 'run.completed', 'run.failed', 'run.cancelled'].includes(event.type)) return
        terminalRuns.add(event.run_id)
        if (terminalRuns.size > maxQueuedFrames) terminalRuns.delete(terminalRuns.values().next().value!)
        for (const lane of link.lanes.values()) lane.volatile?.finishRun(event.run_id)
    }

    /** A replay lane buffers live frames until the final page covers its fixed fence. */
    async function replay(link: Connection, lane: Lane) {
        const { subscription } = lane
        const pending = lane.replay!
        const through = pending.fence
        const current = () => connection === link && lane.phase === 'active' && subscription.lane === lane

        try {
            while (subscription.cursor !== through) {
                const after = subscription.cursor!
                const url = new URL(eventsUrl)
                url.search = new URLSearchParams({
                    topic: JSON.stringify(subscription.topic), after, through, limit: String(defaultPageSize),
                }).toString()
                const timeout = setTimeout(() => pending.abort.abort(), commandTimeout)
                let value: unknown
                try {
                    value = await readReplay(await http.request(url, pending.abort.signal))
                } finally {
                    clearTimeout(timeout)
                }
                if (!current()) return
                if (!isEventPage(value) || value.data.length > defaultPageSize || value.meta.through !== through) {
                    throw new Error('Invalid stream replay page.')
                }

                const end = value.meta.next_cursor ?? through
                acceptCursor(after, end)
                if (value.meta.has_more) acceptCursor(end, through)
                let previous = after
                for (const entry of value.data) {
                    acceptCursor(previous, entry.cursor)
                    acceptCursor(entry.cursor, end, true)
                    if (entry.event.workspace_id !== workspaceId) throw new Error('Stream replay has the wrong workspace.')
                    previous = entry.cursor
                }
                for (const entry of value.data) {
                    applyDurable(link, lane, { type: 'event', subscription_id: lane.id, ...entry })
                    if (!current()) return
                }
                subscription.cursor = end
            }
            for (const frame of pending.frames) {
                applyDurable(link, lane, frame)
                if (!current()) return
            }
            link.bufferedFrames -= pending.frames.length
            link.bufferedBytes -= pending.bytes
            lane.replay = undefined
        } catch (error) {
            if (!current()) return
            if (error instanceof ApiError) {
                if (error.status === 401) return authenticate(link)
                if (error.status === 410 || error.code === 'invalid_cursor' || error.code === 'cursor_expired') {
                    // Replay HTTP errors do not themselves retire the live lane.
                    // Queue the unsubscribe before installing a fresh lane.
                    subscription.cursor = undefined
                    subscription.seen.clear()
                    leave(link, lane)
                    return
                }
                if (error.status === 403 || error.status === 404) {
                    subscriptions.delete(subscription.key)
                    onError?.(new Error(error.message))
                    leave(link, lane)
                    return
                }
            }
            recover(link)
        }
    }

    function acknowledge(link: Connection, lane: Lane, through?: string | null) {
        if (lane.phase !== 'pending') throw new Error('Unexpected stream subscribe receipt.')
        clearTimeout(lane.timeout)
        lane.phase = 'active'
        const { subscription } = lane
        if (!isDurable(subscription.topic)) {
            if (through != null) throw new Error('Unexpected durable fence.')
            lane.volatile = createEphemeralLane(subscription.topic, subscription.receive, terminalRuns, () => leave(link, lane))
            return
        }
        if (!through) throw new Error('Missing durable fence.')
        if (subscription.cursor === undefined) {
            subscription.cursor = through
            refresh()
        } else {
            acceptCursor(subscription.cursor, through, true)
            if (subscription.cursor !== through) {
                lane.replay = { fence: through, frames: [], bytes: 0, abort: new AbortController() }
                void replay(link, lane)
            }
        }
    }

    function handleError(link: Connection, frame: ErrorFrame) {
        const lane = frame.subscription_id ? link.lanes.get(frame.subscription_id) : undefined
        if (frame.action === 'reconnect') return recover(link)
        if (frame.action === 'refresh_credentials') return authenticate(link)
        if (frame.action === 'upgrade_client' || (frame.code === 'forbidden' && !frame.subscription_id)) {
            paused = true
            close(link)
            onError?.(new Error(frame.message))
            return
        }
        if (frame.action === 'resnapshot') {
            if (lane?.phase === 'closing') return
            if (lane) return reset(link, lane)
            return recover(link)
        }

        // A semantic rejection is scoped to the command/lane. Keep unrelated
        // subscriptions on the healthy wire.
        if (lane?.phase === 'closing') {
            if (frame.code !== 'unknown_subscription') return
            release(link, lane)
            installWaiting(link)
            return
        }
        if (lane && (lane.phase === 'pending' || frame.code === 'forbidden')) {
            subscriptions.delete(lane.subscription.key)
            release(link, lane)
            installWaiting(link)
        }
        onError?.(new Error(frame.message))
    }

    function dispatch(link: Connection, frame: ServerFrame, bytes: number) {
        if (!link.hello) {
            if (frame.type !== 'hello' || frame.workspace_id !== workspaceId) throw new Error('Invalid stream hello.')
            link.hello = frame
            installWaiting(link)
            if (connectedBefore) refresh()
            connectedBefore = true
            return
        }
        if (frame.type === 'ping') return command(link, { type: 'pong', nonce: frame.nonce })
        if (frame.type === 'error') return handleError(link, frame)
        if (frame.type === 'hello') throw new Error('Duplicate stream hello.')
        const lane = link.lanes.get(frame.subscription_id)
        if (!lane) throw new Error('Frame for an unknown stream lane.')
        if (frame.type === 'unsubscribed') {
            if (lane.phase !== 'closing') throw new Error('Unexpected stream unsubscribe receipt.')
            release(link, lane)
            return installWaiting(link)
        }
        if (lane.phase === 'closing') return
        if (frame.type === 'subscribed') return acknowledge(link, lane, frame.through)
        if (lane.phase !== 'active') throw new Error('Stream delivered before acknowledgement.')
        if (frame.type === 'ephemeral') {
            if (!lane.volatile) throw new Error('Ephemeral frame on a durable lane.')
            return lane.volatile.apply(frame)
        }
        if (lane.volatile) throw new Error('Durable frame on an ephemeral lane.')
        if (lane.replay) {
            if (link.bufferedFrames >= maxQueuedFrames || link.bufferedBytes + bytes > maxQueuedBytes) return recover(link)
            link.bufferedFrames++
            link.bufferedBytes += bytes
            lane.replay.bytes += bytes
            lane.replay.frames.push(frame)
        } else applyDurable(link, lane, frame)
    }

    function receive(link: Connection, raw: unknown) {
        if (connection !== link) return
        try {
            const { frame, bytes } = parseFrame(raw)
            dispatch(link, frame, bytes)
            if (connection === link) armWatchdog(link)
        } catch {
            recover(link)
        }
    }

    return {
        subscribe({ event }, receiveEvent, { topic, params }) {
            if (disposed) return () => {}
            if ('workspaceId' in params && params.workspaceId !== workspaceId) return () => {}
            let selector: WireTopic
            try {
                selector = wireTopic(topic, params)
            } catch (error) {
                if (error instanceof Error) onError?.(error)
                return () => {}
            }
            const key = JSON.stringify(selector)
            const receive = (payload: unknown) => projectTopicPayload(topic, params, event, payload, receiveEvent, refresh)
            let subscription = subscriptions.get(key)
            if (subscription) subscription.listeners.add(receive)
            else {
                if (subscriptions.size >= maxSubscriptions) {
                    onError?.(new Error('Realtime subscription limit reached.'))
                    return () => {}
                }
                const listeners = new Set([receive])
                subscription = {
                    key, listeners, topic: selector, seen: new Map(),
                    receive: payload => { for (const listener of listeners) listener(payload) },
                }
                subscriptions.set(key, subscription)
                if (connection?.hello) install(connection, subscription)
                else open()
            }
            return () => {
                if (!subscription.listeners.delete(receive) || subscription.listeners.size) return
                if (subscriptions.get(key) !== subscription) return
                subscriptions.delete(key)
                if (connection && subscription.lane) leave(connection, subscription.lane)
                if (!subscriptions.size) {
                    clearTimeout(retry)
                    retry = undefined
                    // Keep a healthy wire long enough for the final unsubscribe
                    // receipt. An in-progress handshake has no lane to release.
                    if (connection && !connection.hello) close(connection)
                }
            }
        },
        onReconnect(handler) {
            refreshHandlers.add(handler)
            return () => { refreshHandlers.delete(handler) }
        },
        disconnect() {
            disposed = true
            clearTimeout(retry)
            if (connection) close(connection)
            subscriptions.clear()
            terminalRuns.clear()
            refreshHandlers.clear()
        },
    }
}
