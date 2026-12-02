import { mount } from '@vue/test-utils'
import { nextTick } from 'vue'
import { describe, expect, it } from 'vitest'
import FileInlineRename from './FileInlineRename.vue'

describe('FileInlineRename', () => {
  it('commits a changed name with Enter and cancels with Escape', async () => {
    const editor = mount(FileInlineRename, {
      props: { modelValue: 'old.txt', displayName: 'old.txt', editing: false },
      attachTo: document.body,
    })
    await editor.setProps({ editing: true })
    await nextTick()
    const input = editor.get('input')
    expect(document.activeElement).toBe(input.element)
    await input.setValue('new.txt')
    await input.trigger('keydown.enter')
    expect(editor.emitted('update:modelValue')).toEqual([['new.txt']])
    expect(editor.emitted('commit')).toHaveLength(1)
    await input.trigger('keydown.escape')
    expect(editor.emitted('cancel')).toHaveLength(1)
    editor.unmount()
  })
})
