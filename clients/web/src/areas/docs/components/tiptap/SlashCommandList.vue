<template>
  <div
    class="w-64 max-h-72 overflow-y-auto rounded-lg border border-olympus-border bg-olympus-elevated shadow-lg py-1"
  >
    <button
      v-for="(item, index) in items"
      :key="item.id"
      type="button"
      :class="[
        'flex items-center gap-3 w-full px-3 py-2 text-left transition-colors duration-75',
        index === selectedIndex
          ? 'bg-olympus-sidebar'
          : 'hover:bg-olympus-glass-hover/50',
      ]"
      @click="selectItem(index)"
      @mouseenter="selectedIndex = index"
    >
      <div class="w-8 h-8 rounded-md bg-olympus-sidebar flex items-center justify-center shrink-0">
        <Icon :name="item.icon" class="w-4 h-4 text-olympus-text-muted" />
      </div>
      <div class="min-w-0">
        <p class="text-sm font-medium text-olympus-text truncate">{{ item.label }}</p>
        <p class="text-xs text-olympus-text-muted truncate">{{ item.description }}</p>
      </div>
    </button>

    <div
      v-if="items.length === 0"
      class="px-3 py-4 text-center text-sm text-olympus-text-muted"
    >
      No results
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import type { SlashCommandItem } from './slash-commands'

const props = defineProps<{
  items: SlashCommandItem[]
  command: (item: SlashCommandItem) => void
}>()

const selectedIndex = ref(0)

// Reset keyboard focus whenever filtering changes the visible command set.
watch(() => props.items, () => {
  selectedIndex.value = 0
})

const selectItem = (index: number) => {
  // TipTap can call this from keyboard or mouse handlers; guard against stale
  // indexes when the command list changes mid-interaction.
  const item = props.items[index]
  if (item) {
    props.command(item)
  }
}

const onKeyDown = (event: KeyboardEvent): boolean => {
  if (!props.items.length) return false
  if (event.key === 'ArrowUp') {
    // Wrap navigation so the popup behaves like a native command palette.
    selectedIndex.value = (selectedIndex.value + props.items.length - 1) % props.items.length
    return true
  }
  if (event.key === 'ArrowDown') {
    selectedIndex.value = (selectedIndex.value + 1) % props.items.length
    return true
  }
  if (event.key === 'Enter') {
    selectItem(selectedIndex.value)
    return true
  }
  return false
}

defineExpose({ onKeyDown })
</script>
