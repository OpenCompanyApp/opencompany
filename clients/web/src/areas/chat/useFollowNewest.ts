import { watch, type Ref } from 'vue'

/** Distance in pixels at which the reader still counts as being at the end. */
const slack = 32

/**
 * Keep a scrolling history at its newest end while its content changes height.
 * Task details, approvals and images arrive after the messages, so one jump
 * when the messages render is not enough. A reader who scrolls up is left alone.
 */
export function useFollowNewest(view: Ref<HTMLElement | null>, content: Ref<HTMLElement | null>) {
  let following = true
  let top = 0

  function pin() {
    const element = view.value
    if (!following || !element) return
    element.scrollTop = element.scrollHeight
    top = element.scrollTop
  }

  // Growing content does not move scrollTop, and its scroll events can arrive
  // late. Only a move upwards that ends above the newest message is the reader.
  function onScroll() {
    const element = view.value
    if (!element) return
    if (element.scrollHeight - element.clientHeight - element.scrollTop <= slack) following = true
    else if (element.scrollTop < top) following = false
    top = element.scrollTop
  }

  watch([view, content], ([element, inner], _, cleanup) => {
    if (!element || !inner) return
    const observer = new ResizeObserver(pin)
    observer.observe(element)
    observer.observe(inner)
    element.addEventListener('scroll', onScroll, { passive: true })
    cleanup(() => {
      observer.disconnect()
      element.removeEventListener('scroll', onScroll)
    })
  }, { flush: 'post', immediate: true })

  return {
    /** Move to the newest end and stay there. */
    follow() {
      following = true
      pin()
    },
    /** Stay where the reader is, for example at a linked message. */
    release() {
      following = false
    },
  }
}
