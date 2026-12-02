import { WebSocket as WsClient } from 'ws'
import { createRealtime } from '@/realtime/adapter'
import { createStreamTransport } from '@/realtime/transports/stream'

const origin = process.env.AVOK_STREAM_TEST_ORIGIN!
const cookie = process.env.AVOK_STREAM_TEST_COOKIE!
const workspaceId = process.env.AVOK_STREAM_TEST_WORKSPACE!
const notificationId = 'avok-live-stream-fixture'

// Use a real Node socket with the disposable app's cookie and Origin. The
// adapter still negotiates its own subprotocol and processes its own frames.
class FixtureWebSocket extends WsClient {
    constructor(url: string | URL, protocols: string | string[]) {
        super(url, protocols, { headers: { Cookie: cookie, Origin: origin }, perMessageDeflate: false })
        this.addEventListener('message', event => {
            const frame = JSON.parse(String(event.data))
            if (frame.type === 'subscribed') process.stdout.write('AVOK_STREAM_SUBSCRIBED\n')
        })
    }
}

Object.defineProperty(globalThis, 'window', { value: { location: new URL(origin) } })
Object.defineProperty(globalThis, 'WebSocket', { value: FixtureWebSocket })

const realtime = createRealtime(createStreamTransport(
    { driver: 'stream', url: '/api/v1/workspaces/' },
    { workspaceId, platform: { credentials: 'cookie', readCookies: () => cookie } },
))

const stop = setTimeout(() => {
    realtime.disconnect()
    process.exitCode = 1
}, 15_000)

realtime.subscribe('notification.created', { userId: 'fixture' }, ({ notification }) => {
    if (notification.id !== notificationId || notification.workspace_id !== workspaceId) return
    clearTimeout(stop)
    realtime.disconnect()
    process.exitCode = 0
})
