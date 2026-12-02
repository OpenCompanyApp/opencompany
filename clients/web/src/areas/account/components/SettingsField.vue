<template>
  <!-- Shared settings field wrapper: label/description/errors stay consistent across integration and model settings. -->
  <div class="space-y-2">
    <div class="flex items-center justify-between gap-4">
      <div>
        <label :for="$props.for" class="block text-sm font-medium text-neutral-900 dark:text-white">
          {{ label }}
          <span v-if="required" class="text-red-500 ml-0.5">*</span>
        </label>
        <p v-if="description" class="text-xs text-neutral-500 dark:text-neutral-300 mt-0.5">
          {{ description }}
        </p>
      </div>
      <slot name="aside" />
    </div>
    <div class="relative">
      <slot />
    </div>
    <Transition
      enter-active-class="transition-opacity duration-150 ease-out"
      leave-active-class="transition-opacity duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <p
        v-if="error"
        class="text-xs text-red-500 flex items-center gap-1"
      >
        <Icon name="ph:warning-circle" class="w-3.5 h-3.5" />
        {{ error }}
      </p>
    </Transition>
    <Transition
      enter-active-class="transition-opacity duration-150 ease-out"
      leave-active-class="transition-opacity duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <p
        v-if="hint && !error"
        class="text-xs text-neutral-400 dark:text-neutral-400 flex items-center gap-1"
      >
        <Icon name="ph:info" class="w-3.5 h-3.5" />
        {{ hint }}
      </p>
    </Transition>
  </div>
</template>

<script setup lang="ts">
import Icon from '@/components/shared/Icon.vue'

// The control itself is provided through the default slot so inputs, selects,
// toggles, and custom pickers can share one validation shell.
withDefaults(defineProps<{
  label: string
  for?: string
  description?: string
  hint?: string
  error?: string
  required?: boolean
}>(), {
  required: false,
})
</script>
