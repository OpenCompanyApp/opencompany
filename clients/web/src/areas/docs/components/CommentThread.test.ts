import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import CommentThread from './CommentThread.vue'
import type { CommentThread as Thread } from '../types'

const comment: Thread = {
  id: 'comment', content: 'A review note', resolved: false, createdAt: null, replies: [],
}

describe('comment thread', () => {
  it('passes a reply with the current parent ID', async () => {
    const view = mount(CommentThread, { props: { comment }, global: { stubs: { Icon: true } } })
    await view.findAll('button').find(button => button.text() === 'Reply')!.trigger('click')
    await view.get('textarea').setValue('  A reply  ')
    await view.findAll('button').filter(button => button.text() === 'Reply').at(-1)!.trigger('click')
    expect(view.emitted('reply')).toEqual([['comment', 'A reply']])
  })

  it('shows replies without write controls for a workspace viewer', () => {
    const reply = { ...comment, id: 'reply', content: 'Nested reply' }
    const view = mount(CommentThread, {
      props: { comment: { ...comment, replies: [reply] }, readOnly: true },
      global: { stubs: { Icon: true } },
    })
    expect(view.text()).toContain('Nested reply')
    expect(view.findAll('button')).toHaveLength(0)
  })
})
