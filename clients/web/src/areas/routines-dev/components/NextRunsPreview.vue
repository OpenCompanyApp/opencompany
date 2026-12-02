<template>
  <div class="bg-neutral-50 dark:bg-neutral-800/50 rounded-xl p-4 space-y-3">
    <div class="flex items-center gap-2 text-sm font-medium text-neutral-700 dark:text-neutral-200">
      <Icon name="ph:clock-countdown" class="w-4 h-4" />
      <span>Next runs</span>
    </div>

    <p v-if="waiting" role="status" class="text-xs text-neutral-500">Checking schedule…</p>
    <p v-else-if="error" role="alert" class="text-xs text-red-600 dark:text-red-400">{{ error.message }}</p>
    <div v-else-if="runs.length" class="space-y-2">
      <div
        v-for="(run, i) in runs"
        :key="i"
        class="flex items-center justify-between text-sm"
      >
        <div class="flex items-center gap-2">
          <div
            :class="[
              'w-1.5 h-1.5 rounded-full',
              i === 0 ? 'bg-green-500' : 'bg-neutral-300 dark:bg-neutral-600',
            ]"
          />
          <span class="text-neutral-700 dark:text-neutral-300">
            {{ formatDateTime(run) }}
          </span>
        </div>
        <span class="text-xs text-neutral-400 dark:text-neutral-500">
          {{ formatRelative(run) }}
        </span>
      </div>
    </div>

    <div v-else class="text-sm text-neutral-400 dark:text-neutral-500 py-2">
      Configure a schedule to see upcoming runs
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useSchedulePreview } from '../queries'

const props = defineProps<{ expression: string; timezone?: string }>()
const { id } = useCurrentWorkspace()
const settledExpression = ref(props.expression)

watch(() => props.expression, (expression, _, cleanup) => {
  const timer = setTimeout(() => { settledExpression.value = expression }, 250)
  cleanup(() => clearTimeout(timer))
})
const { data, isPending, error } = useSchedulePreview(id, settledExpression, () => props.timezone)
const waiting = computed(() => settledExpression.value !== props.expression || (!!settledExpression.value && isPending.value))
const runs = computed(() => (data.value?.next_runs ?? []).map(instant => new Date(instant)))

function formatDateTime(date: Date): string {
  return date.toLocaleDateString('en-US', {
    timeZone: props.timezone,
    weekday: 'short',
    month: 'short',
    day: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  })
}

function formatRelative(date: Date): string {
  const now = new Date()
  const diff = date.getTime() - now.getTime()
  const seconds = Math.floor(diff / 1000)
  const minutes = Math.floor(diff / 60000)
  const hours = Math.floor(diff / 3600000)
  const days = Math.floor(diff / 86400000)

  if (seconds < 60) return `in ${seconds}s`
  if (minutes < 60) return `in ${minutes}m`
  if (hours < 24) return `in ${hours}h`
  if (days === 1) return 'tomorrow'
  if (days < 7) return `in ${days} days`
  return `in ${Math.floor(days / 7)} weeks`
}
</script>
