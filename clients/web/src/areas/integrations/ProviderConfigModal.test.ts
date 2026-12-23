import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, expect, it, vi } from 'vitest'
import type { components } from '@/api/schema'
import ProviderConfigModal from './ProviderConfigModal.vue'

const provider = vi.hoisted(() => vi.fn())
const updateProvider = vi.hoisted(() => vi.fn())
vi.mock('./queries', () => ({ useIntegrationQueries: () => ({ provider }) }))
vi.mock('./mutations', () => ({ useIntegrationMutations: () => ({ updateProvider }) }))

const settings: components['schemas']['ProviderSettings'] = {
  id: 'openrouter', name: 'OpenRouter', description: '', icon: 'ph:gear', api_format: 'openai_compat', api_key_url: null,
  models: { auto: 'Auto' }, enabled: true, configured: true, installation_key: true, fields: [],
  config: { url: 'https://openrouter.example/v1', default_model: 'auto' }, credentials: { api_key: false },
}

beforeEach(() => {
  provider.mockResolvedValue(settings)
  updateProvider.mockReset().mockResolvedValue(settings)
})

async function open() {
  const modal = { template: '<div><slot /><slot name="footer" /></div>' }
  const wrapper = mount(ProviderConfigModal, {
    props: { integrationId: 'openrouter', open: false }, global: { stubs: { Modal: modal, Icon: true } },
  })
  await wrapper.setProps({ open: true })
  await flushPromises()
  const save = wrapper.findAll('button').find(button => button.text() === 'Save Configuration')!
  return { wrapper, save }
}

it('saves without a key when the installation has one, and keeps its endpoint', async () => {
  const { wrapper, save } = await open()
  expect(wrapper.text()).toContain('This installation already has a key for OpenRouter.')
  await save.trigger('click')
  expect(updateProvider).toHaveBeenCalledWith({
    kind: 'ai', provider: 'openrouter', body: { enabled: true, config: { default_model: 'auto' } },
  })
})

it('asks for a key when the workspace picks another endpoint', async () => {
  const { wrapper, save } = await open()
  await wrapper.get('input[type="url"]').setValue('https://proxy.example/v1')
  expect(wrapper.text()).not.toContain('This installation already has a key')
  expect(save.attributes('disabled')).toBeDefined()
  await wrapper.get('input[type="password"]').setValue('example')
  await save.trigger('click')
  expect(updateProvider.mock.calls[0][0].body.config).toMatchObject({ url: 'https://proxy.example/v1', api_key: 'example' })
})

it('names its switch and reports the state', async () => {
  const { wrapper } = await open()
  const toggle = wrapper.get('[role="switch"]')
  expect(wrapper.get(`[id="${toggle.attributes('aria-labelledby')}"]`).text()).toBe('Enable Integration')
  expect(toggle.attributes('aria-checked')).toBe('true')
  await toggle.trigger('click')
  expect(toggle.attributes('aria-checked')).toBe('false')
})
