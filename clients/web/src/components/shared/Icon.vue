<script lang="ts">
import { addCollection, Icon as IconifyIcon } from '@iconify/vue/offline'
import collections from './icons.generated'

// Register once before any shared wrapper renders. The offline entry point has
// no API provider, so even unknown names from saved data cannot trigger egress.
for (const collection of collections) addCollection(collection)
</script>

<script setup lang="ts">
import { computed, type HTMLAttributes } from 'vue'

interface Props {
  name?: string
  icon?: string
  class?: HTMLAttributes['class']
}

const props = defineProps<Props>()

// Support both 'name' and 'icon' props for backwards compatibility
const iconName = computed(() => props.icon || props.name || '')
</script>

<template>
  <IconifyIcon :icon="iconName" :class="props.class" />
</template>
