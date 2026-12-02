import Echo from 'laravel-echo'
import Pusher from 'pusher-js'
import type { components } from '@/api/schema'
import { xsrfToken } from '@/api/platform'
import { createRealtime, type RealtimeTransport } from '../adapter'
import type { PresenceEvent, PresenceMember } from '../topics'

type Config = Extract<NonNullable<components['schemas']['ClientConfig']['realtime']>, { driver: 'reverb' }>

/** Echo owns channels and Pusher owns reconnection. API pages only see typed topics. */
export function createEchoRealtime(config: Config) {
    const secure = config.scheme === 'https'
    const pusher = new Pusher(config.key, {
        cluster: '',
        wsHost: config.host,
        wsPort: config.port,
        wssPort: config.port,
        forceTLS: secure,
        enabledTransports: ['ws', 'wss'],
        channelAuthorization: {
            endpoint: config.auth_endpoint,
            transport: 'ajax',
            headersProvider: () => {
                const token = xsrfToken(document.cookie)
                return token ? { Accept: 'application/json', 'X-XSRF-TOKEN': token } : { Accept: 'application/json' }
            },
        },
    })
    const echo = new Echo({ broadcaster: 'reverb', client: pusher, withoutInterceptors: true })
    const refs = new Map<string, number>()

    const transport: RealtimeTransport = {
        subscribe({ kind, channel, event }, receive) {
            const wire = `${kind}-${channel}`
            refs.set(wire, (refs.get(wire) ?? 0) + 1)

            const presence = kind === 'presence' ? echo.join(channel) : undefined
            const subscription = presence ?? echo.private(channel)
            const broadcast = (payload: unknown) => receive(payload)
            if (presence) {
                const emit = (event: PresenceEvent) => receive(event)
                presence
                    .here((members: PresenceMember[]) => emit({ type: 'snapshot', members }))
                    .joining((member: PresenceMember) => emit({ type: 'joined', member }))
                    .leaving((member: PresenceMember) => emit({ type: 'left', id: member.id }))
                    .listen('.' + event, ({ user }: { user: PresenceMember }) => emit({ type: 'updated', member: user }))
            } else {
                subscription.listen(event, broadcast)
            }

            return () => {
                if (!presence) subscription.stopListening(event, broadcast)
                const remaining = (refs.get(wire) ?? 1) - 1
                if (remaining === 0) {
                    echo.leaveChannel(wire)
                    refs.delete(wire)
                } else {
                    refs.set(wire, remaining)
                }
            }
        },
        onReconnect(handler) {
            let connectedBefore = pusher.connection.state === 'connected'
            const connected = () => {
                if (connectedBefore) handler()
                connectedBefore = true
            }
            pusher.connection.bind('connected', connected)
            return () => pusher.connection.unbind('connected', connected)
        },
        disconnect: () => echo.disconnect(),
    }

    return createRealtime(transport)
}
