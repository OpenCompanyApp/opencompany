import { VueQueryPlugin, QueryClient } from '@tanstack/vue-query'
import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import MiniApp from './MiniApp.vue'

afterEach(() => {
  delete window.Telegram
  vi.unstubAllGlobals()
})

describe('Telegram Mini App entry', () => {
  it('explains how to launch when no signed data is available', () => {
    const fetch = vi.fn()
    vi.stubGlobal('fetch', fetch)
    const wrapper = mount(MiniApp, { global: { plugins: [[VueQueryPlugin, { queryClient: new QueryClient() }]] } })
    expect(wrapper.text()).toContain('Open from Telegram')
    expect(fetch).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})
