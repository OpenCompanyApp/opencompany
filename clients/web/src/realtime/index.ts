import type { components } from '@/api/schema'
import type { createRealtime } from './adapter'

type Config = NonNullable<components['schemas']['ClientConfig']['realtime']>

export async function connectRealtime(config: Config): Promise<ReturnType<typeof createRealtime>> {
    switch (config.driver) {
        case 'reverb': {
            const { createEchoRealtime } = await import('./transports/reverb')
            return createEchoRealtime(config)
        }
        case 'stream':
            throw new Error('The OpenCompany stream transport is not implemented yet.')
    }
}
