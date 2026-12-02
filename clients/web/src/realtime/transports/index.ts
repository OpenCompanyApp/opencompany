import type { components } from '@/api/schema'
import type { Platform } from '@/api/platform'
import type { createRealtime } from '../adapter'

type Config = NonNullable<components['schemas']['ClientConfig']['realtime']>

export interface RealtimeContext {
    workspaceId: string
    platform?: Platform
    refreshCredentials?: () => Promise<boolean>
    onError?: (error: Error) => void
}

/** Resolves the installation's transport without exposing it to topic consumers. */
export async function connectRealtime(config: Config, context: RealtimeContext): Promise<ReturnType<typeof createRealtime>> {
    switch (config.driver) {
        case 'reverb': {
            const { createEchoRealtime } = await import('./reverb')
            return createEchoRealtime(config)
        }
        case 'stream': {
            const { createRealtime } = await import('../adapter')
            const { createStreamTransport } = await import('./stream')
            return createRealtime(createStreamTransport(config, context))
        }
    }
}
