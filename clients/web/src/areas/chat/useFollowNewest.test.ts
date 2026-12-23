import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, ref } from 'vue'
import { useFollowNewest } from './useFollowNewest'

let resized: () => void

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class {
    constructor(callback: () => void) { resized = callback }
    observe() {}
    disconnect() {}
  })
})
afterEach(() => vi.unstubAllGlobals())

/** jsdom has no layout, so the test sets the height and moves the view itself. */
async function history() {
  let follower!: ReturnType<typeof useFollowNewest>
  const wrapper = mount(defineComponent(() => {
    const view = ref<HTMLElement | null>(null)
    const content = ref<HTMLElement | null>(null)
    follower = useFollowNewest(view, content)
    return () => h('div', { ref: view }, h('div', { ref: content }))
  }))
  await nextTick()
  const view = wrapper.element as HTMLElement
  let height = 1000
  let top = 0
  Object.defineProperties(view, {
    clientHeight: { value: 400 },
    scrollHeight: { get: () => height },
    scrollTop: { get: () => top, set: (value: number) => { top = Math.min(value, height - 400) } },
  })
  return {
    view,
    follower,
    resize: (value: number) => { height = value; resized() },
    scroll: (value: number) => { view.scrollTop = value; view.dispatchEvent(new Event('scroll')) },
  }
}

it('stays at the newest message while details load below it', async () => {
  const { view, follower, resize } = await history()
  follower.follow()
  expect(view.scrollTop).toBe(600)
  resize(1550)
  expect(view.scrollTop).toBe(1150)
})

it('keeps following when a scroll event arrives after the content grew', async () => {
  const { view, follower, resize } = await history()
  follower.follow()
  resize(1550)
  view.dispatchEvent(new Event('scroll'))
  resize(2000)
  expect(view.scrollTop).toBe(1600)
})

it('leaves a reader who scrolled up alone until they return to the end', async () => {
  const { view, follower, resize, scroll } = await history()
  follower.follow()
  scroll(200)
  resize(1550)
  expect(view.scrollTop).toBe(200)
  scroll(1140)
  resize(1600)
  expect(view.scrollTop).toBe(1200)
})

it('does not leave a linked message when details load', async () => {
  const { view, follower, resize, scroll } = await history()
  follower.release()
  scroll(300)
  resize(1550)
  expect(view.scrollTop).toBe(300)
})
