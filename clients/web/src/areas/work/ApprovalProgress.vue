<script setup lang="ts">
import { computed } from 'vue'
import type { components } from '@/api/schema'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'

const props = defineProps<{
  approval: Pick<components['schemas']['WorkApproval'], 'required_approvals' | 'decisions' | 'status'>
}>()

// The Avok stack adopts the required contract fields after this SPA lands.
const decisions = computed(() => props.approval.decisions ?? [])
const approved = computed(() => decisions.value.filter(entry => entry.decision === 'approved').length)
const remaining = computed(() => props.approval.required_approvals - approved.value)
const time = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
</script>

<template>
  <div v-if="approval.required_approvals > 1 || decisions.length" class="space-y-1.5 text-xs text-neutral-500 dark:text-neutral-400">
    <p v-if="approval.required_approvals > 1" class="font-medium text-neutral-700 dark:text-neutral-200">
      {{ approved }} of {{ approval.required_approvals }} approvals
      <span v-if="approval.status === 'partially_approved' && remaining > 0" class="text-blue-700 dark:text-blue-300">
        · Waiting for {{ remaining }} more
      </span>
    </p>
    <ul v-if="decisions.length" aria-label="Recorded decisions" class="space-y-1">
      <li v-for="entry in decisions" :key="entry.actor.id" class="flex flex-wrap items-center gap-x-1.5 gap-y-1">
        <AgentAvatar :user="{ ...entry.actor, avatar: entry.actor.avatar_url ?? undefined }" size="xs" />
        <span>{{ entry.decision === 'approved' ? 'Approved' : 'Rejected' }} by {{ entry.actor.name }}</span>
        <time :datetime="entry.decided_at">{{ time.format(new Date(entry.decided_at)) }}</time>
      </li>
    </ul>
  </div>
</template>
