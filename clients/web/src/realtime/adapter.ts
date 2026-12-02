import { topics, type PresenceEvent, type Topic, type TopicEvent, type TopicParams } from './topics'

export interface TransportSubscription {
    kind: 'private' | 'presence'
    channel: string
    event: string
}

export interface RealtimeTransport {
    subscribe(
        subscription: TransportSubscription,
        receive: (event: unknown) => void,
        selection: { topic: Topic; params: TopicParams<Topic> },
    ): () => void
    onReconnect(handler: () => void): () => void
    disconnect(): void
}

/**
 * Shares one wire listener per topic and selector. The last subscriber
 * releases it, so mounting a second view never disconnects the first view.
 */
export function createRealtime(transport: RealtimeTransport) {
    const subscriptions = new Map<string, { handlers: Set<(event: never) => void>; stop: () => void }>()

    function subscribe<T extends Topic>(topic: T, params: TopicParams<T>, handler: (event: TopicEvent<T>) => void) {
        const { kind, channel, event } = topics[topic]
        const name = (channel as (scope: TopicParams<T>) => string)(params)
        const selectors = Object.entries(params).filter(([, value]) => value !== undefined).sort(([a], [b]) => a.localeCompare(b))
        const key = JSON.stringify([topic, name, selectors])
        const listener = (payload: never) => handler(payload)
        let entry = subscriptions.get(key)
        if (!entry) {
            const handlers = new Set([listener])
            const stop = transport.subscribe({ kind, channel: name, event }, payload => {
                for (const receive of handlers) receive(payload as never)
            }, { topic, params })
            entry = { handlers, stop }
            subscriptions.set(key, entry)
        } else {
            entry.handlers.add(listener)
        }

        return () => {
            if (!entry.handlers.delete(listener) || entry.handlers.size) return
            entry.stop()
            subscriptions.delete(key)
        }
    }

    return {
        subscribe,
        onReconnect: transport.onReconnect,
        disconnect() {
            for (const entry of subscriptions.values()) {
                entry.stop()
                entry.handlers.clear()
            }
            subscriptions.clear()
            transport.disconnect()
        },
    }
}

/** Replaces the roster after a reconnect, then applies join, leave and status changes. */
export function applyPresence(members: Map<string, import('./topics').PresenceMember>, event: PresenceEvent) {
    if (event.type === 'snapshot') return new Map(event.members.map(member => [member.id, member]))
    const updated = new Map(members)
    if (event.type === 'left') updated.delete(event.id)
    else if (event.type === 'joined' || updated.has(event.member.id)) updated.set(event.member.id, event.member)
    return updated
}
