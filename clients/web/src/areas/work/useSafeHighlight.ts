import { useHighlight } from '@/composables/useHighlight'

/** The shared highlighter returns its input on failure. Escape that fallback for v-html. */
export function useSafeHighlight() {
  const { highlight } = useHighlight()
  return {
    highlight(value: string, language?: string) {
      const result = highlight(value, language)
      return result === value ? value.replace(/[&<>]/g, character => {
        if (character === '&') return '&amp;'
        return character === '<' ? '&lt;' : '&gt;'
      }) : result
    },
  }
}
