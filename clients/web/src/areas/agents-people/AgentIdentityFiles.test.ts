import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import AgentIdentityFiles from './AgentIdentityFiles.vue'
import type { IdentityFile } from './queries'

const file: IdentityFile = {
  id: 'file', title: 'IDENTITY.md', kind: 'identity', content: '# First', updated_at: '2026-12-02T00:00:00Z',
}

it('refreshes clean drafts and preserves pending edits on realtime updates', async () => {
  const wrapper = mount(AgentIdentityFiles, { props: { files: [file], editable: true } })
  const editor = wrapper.get('textarea')
  await wrapper.setProps({ files: [{ ...file, content: 'Remote edit' }] })
  expect(editor.element.value).toBe('Remote edit')
  await editor.setValue('Local draft')
  await wrapper.setProps({ files: [{ ...file, content: 'Second remote edit' }] })
  expect(editor.element.value).toBe('Local draft')
  await wrapper.findAll('button').find(button => button.text() === 'Save')?.trigger('click')
  expect(wrapper.emitted('save')).toEqual([['identity', 'Local draft']])
})
