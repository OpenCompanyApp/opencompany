import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'
import Icon from './Icon.vue'

it('bundles every icon used by the SPA', () => {
    const generator = fileURLToPath(new URL('../../../scripts/icons.mjs', import.meta.url))
    execFileSync(process.execPath, [generator, '--check'], { stdio: 'pipe' })
})

it('leaves an unknown icon blank without requesting it from a provider', async () => {
    // Persisted records can contain arbitrary names, including custom providers.
    const fetch = vi.fn()
    vi.stubGlobal('fetch', fetch)
    const icon = mount(Icon, { props: { name: 'ph:missing-offline-test-icon' } })
    try {
        expect(icon.find('svg').exists()).toBe(false)
        await icon.setProps({ name: '@custom:ph:missing-offline-test-icon' })
        expect(icon.find('svg').exists()).toBe(false)
        await icon.setProps({ name: 'ph:check' })
        expect(icon.get('svg path').attributes('d')).toBeTruthy()
        expect(fetch).not.toHaveBeenCalled()
    } finally {
        icon.unmount()
        vi.unstubAllGlobals()
    }
})
