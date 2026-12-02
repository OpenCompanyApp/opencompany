import { ref, onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { navigateToArea } from '@/shell/nav'

const commandPaletteOpen = ref(false)

export function useKeyboardShortcuts() {
    const router = useRouter()
    const { workspace } = useCurrentWorkspace()
    const destinations: Record<string, string> = { h: 'chat', c: 'chat', t: 'tasks', d: 'docs', a: 'approvals', o: 'org', s: 'settings' }
    let prefix = ''
    let lastKeyAt = 0

    function handleKey(event: KeyboardEvent) {
        if (event.key === 'Escape') commandPaletteOpen.value = false
        if (event.defaultPrevented || event.repeat || !workspace.value) return
        const target = event.target as HTMLElement | null
        if (target?.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])')) return

        const key = event.key.toLowerCase()
        if (key === 'k' && (event.metaKey || event.ctrlKey)) {
            event.preventDefault()
            commandPaletteOpen.value = true
            return
        }
        if (event.metaKey || event.ctrlKey || event.altKey || commandPaletteOpen.value) return

        if (Date.now() - lastKeyAt < 500) {
            if (prefix === 'g' && Object.hasOwn(destinations, key)) {
                navigateToArea(router, destinations[key], workspace.value.slug)
            }
            if (prefix === 'n' && key === 't') navigateToArea(router, 'tasks', workspace.value.slug, { action: 'new' })
        }
        lastKeyAt = Date.now()
        prefix = key
    }

    onMounted(() => window.addEventListener('keydown', handleKey))
    onUnmounted(() => {
        window.removeEventListener('keydown', handleKey)
        commandPaletteOpen.value = false
    })
    return { commandPaletteOpen }
}
