<script setup lang="ts">
import Icon from '@/components/shared/Icon.vue'

defineProps<{ saving: boolean; saved: boolean }>()
</script>

<template>
  <button
    type="button"
    class="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md transition-colors duration-150"
    :class="saved ? 'text-green-600 dark:text-green-400' : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800'"
    :disabled="saving"
  >
    <Icon :name="saving ? 'ph:spinner' : saved ? 'ph:check' : 'ph:floppy-disk'" class="w-3.5 h-3.5" :class="{ 'animate-spin': saving }" />
    {{ saving ? 'Saving...' : saved ? 'Saved' : 'Save' }}
  </button>
</template>
