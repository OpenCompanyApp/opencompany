<template>
  <div v-if="error" role="alert" class="mb-4 flex flex-wrap items-center justify-between gap-3 text-sm text-red-600 dark:text-red-400">
    {{ error }}
    <Button size="sm" variant="secondary" @click="load">Retry</Button>
  </div>
  <p v-else-if="!settings" role="status" class="text-sm text-neutral-500 dark:text-neutral-400">Loading memory settings…</p>
  <MemorySettings v-else :initial-memory="settings" />
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue'
import type { components } from '@/api/schema'
import Button from '@/components/shared/Button.vue'
import MemorySettings from './MemorySettings.vue'
import { useIntegrationQueries } from './queries'

const queries = useIntegrationQueries()
const settings = ref<components['schemas']['MemoryModelSettings']>()
const error = ref('')

async function load() {
  error.value = ''
  try {
    settings.value = await queries.memory()
  } catch (reason) {
    error.value = reason instanceof Error ? reason.message : 'Could not load memory settings.'
  }
}

onMounted(load)
</script>
