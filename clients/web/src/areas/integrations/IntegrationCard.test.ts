import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import IntegrationCard, { type Integration } from './IntegrationCard.vue'

const fixture: Integration = {
  id: 'mcp:fixture', type: 'mcp', name: 'Fixture', description: 'Remote tools',
  icon: 'ph:plug', mcpServerId: 'fixture', installed: true, toolCount: 2,
}

it('configures an installed MCP server from its card', async () => {
  const card = mount(IntegrationCard, { props: { integration: fixture }, global: { stubs: { Icon: true } } })
  await card.get('[data-test="integration-card"]').trigger('click')
  expect(card.emitted('configure')).toEqual([[fixture]])
})

it('routes an uninstalled provider card into installation', async () => {
  const provider: Integration = {
    id: 'web:fixture', name: 'Fixture', description: 'Search', icon: 'ph:globe',
    type: 'native', installed: false, configurable: true,
  }
  const card = mount(IntegrationCard, { props: { integration: provider }, global: { stubs: { Icon: true } } })
  await card.get('[data-test="integration-card"]').trigger('click')
  expect(card.emitted('install')).toEqual([[provider]])
})
