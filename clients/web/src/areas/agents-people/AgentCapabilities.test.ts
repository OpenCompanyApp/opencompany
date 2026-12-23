import { flushPromises, mount } from '@vue/test-utils'
import { SelectRoot } from 'reka-ui'
import { expect, it, vi } from 'vitest'
import AgentCapabilities from './AgentCapabilities.vue'
import { outcome, type Tool } from './toolRules'

const tool = (id: string, app: string, rule: Tool['rule'] = null): Tool => ({
  id, name: id.replaceAll('_', ' '), description: '', type: 'write', icon: 'ph:table', app, is_integration: false, rule,
  enabled: rule?.permission !== 'deny', requires_approval: rule?.requires_approval ?? false,
})
const deny = { permission: 'deny' as const, requires_approval: false }
const group = (name: string) => ({ name, description: '', icon: 'ph:table', is_integration: false, logo_url: null })

function open(capabilities: Tool[]) {
  const save = vi.fn(async () => {})
  const done = async () => {}
  const wrapper = mount(AgentCapabilities, {
    props: {
      editable: true, canManage: true, capabilities,
      appGroups: [group('Chat'), group('Documents')],
      enabledIntegrations: [], mustWaitForApproval: false, channelPermissions: [], folderPermissions: [],
      fileFolderPermissions: [], agentChannels: [], documentFolders: [], fileFolders: [],
      onApprovalChange: done, onIntegrationsChange: done, onToolGrantsChange: save,
      onChannelsChange: done, onFoldersChange: done, onFileFoldersChange: done,
    },
  })
  const button = (text: string) => wrapper.findAll('button').find(button => button.text().startsWith(text))
  const choose = async (name: string, value: string) => {
    const select = wrapper.findAllComponents(SelectRoot)
      .find(select => select.find('button').attributes('aria-label') === `Rule for ${name}`)
    select?.vm.$emit('update:modelValue', value)
    await flushPromises()
  }
  return { wrapper, save, button, choose }
}

const chat = [tool('read_channel', 'Chat'), tool('send_message', 'Chat')]

it('sends back the stored rules and the changed one, and no rule for the other tools', async () => {
  const { save, button, choose } = open([...chat, tool('delete_document', 'Documents', deny), tool('create_document', 'Documents')])
  expect(button('Save tool permissions')).toBeUndefined()
  await button('Chat')?.trigger('click')
  await choose('send message', 'approval')
  await button('Save tool permissions')?.trigger('click')
  expect(save).toHaveBeenCalledExactlyOnceWith([
    { scope_key: 'send_message', permission: 'allow', requires_approval: true },
    { scope_key: 'delete_document', permission: 'deny', requires_approval: false },
  ])
  await flushPromises()
  expect(button('Save tool permissions')).toBeUndefined()
})

it('keeps a rule that another admin adds before the save', async () => {
  const { wrapper, save, button, choose } = open([...chat, tool('delete_document', 'Documents')])
  await button('Chat')?.trigger('click')
  await choose('send message', 'deny')
  await wrapper.setProps({ capabilities: [...chat, tool('delete_document', 'Documents', deny)] })
  await button('Save tool permissions')?.trigger('click')
  expect(save).toHaveBeenCalledExactlyOnceWith([
    { scope_key: 'send_message', ...deny },
    { scope_key: 'delete_document', ...deny },
  ])
})

it('removes a rule with Default and has nothing to save after a change is undone', async () => {
  const { save, button, choose } = open([...chat, tool('delete_document', 'Documents', deny)])
  await button('Documents')?.trigger('click')
  await choose('delete document', 'default')
  await choose('delete document', 'deny')
  expect(button('Save tool permissions')).toBeUndefined()
  await choose('delete document', 'default')
  await button('Save tool permissions')?.trigger('click')
  expect(save).toHaveBeenCalledExactlyOnceWith([])
})

it('names an outcome that the tool\'s own rule does not explain', () => {
  const allow = tool('create_document', 'Documents', { permission: 'allow', requires_approval: false })
  expect(outcome(allow)).toBe('')
  expect(outcome({ ...allow, enabled: false })).toBe('Another rule denies this now.')
  expect(outcome({ ...tool('delete_document', 'Documents'), requires_approval: true })).toBe('Needs approval now.')
  expect(outcome(tool('delete_document', 'Documents', deny))).toBe('')
})
