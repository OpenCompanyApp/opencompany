<template>
  <div class="flex gap-3">
    <AgentAvatar :user="author" size="md" />
    <div class="min-w-0 flex-1">
      <div class="mb-2 flex items-center gap-2">
        <span class="font-semibold">{{ author.name }}</span>
        <span class="text-xs text-neutral-500 dark:text-neutral-300">{{ timestamp }}</span>
      </div>
      <article class="max-w-md overflow-hidden rounded-lg border border-neutral-200 bg-olympus-surface transition-colors hover:border-neutral-300 dark:border-neutral-700 dark:hover:border-neutral-600">
        <header class="flex items-center gap-3 border-b border-neutral-200 bg-neutral-50 px-4 py-3 dark:border-neutral-700 dark:bg-neutral-800">
          <div class="relative flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-neutral-100 dark:bg-neutral-700">
            <Icon name="ph:warning-circle-fill" data-testid="approval-warning-icon" class="h-4 w-4 text-neutral-600 dark:text-neutral-200" />
            <div class="absolute inset-0 rounded-lg ring-2 ring-neutral-300 dark:ring-neutral-600" />
          </div>
          <div class="min-w-0 flex-1">
            <p class="text-sm font-semibold">{{ request.status === 'partially_approved' ? 'Partially approved' : 'Approval Required' }}</p>
            <p class="flex items-center gap-1.5 text-xs capitalize text-neutral-500 dark:text-neutral-300">
              <Icon :name="typeIcon" class="h-3 w-3" />
              {{ request.type }} request
            </p>
          </div>
        </header>
        <div class="p-4">
          <h4 class="mb-2 text-base font-medium text-neutral-900 dark:text-white">{{ request.title }}</h4>
          <p v-if="request.description" class="mb-4 text-sm leading-relaxed text-neutral-500 dark:text-neutral-300">{{ request.description }}</p>
          <div v-if="request.amount !== null" class="mb-4 flex items-center justify-between gap-2 rounded-lg bg-neutral-50 p-3 dark:bg-neutral-800">
            <span class="text-sm text-neutral-500 dark:text-neutral-300">Amount requested</span>
            <span class="text-lg font-bold text-neutral-900 dark:text-white">{{ currency.format(request.amount) }}</span>
          </div>
          <ApprovalProgress :approval="request" class="mb-3" />
          <div v-if="request.can_resolve" class="mb-3 flex flex-wrap gap-2">
            <Button size="sm" :loading="processing === 'approved'" :disabled="processing !== null" @click="decide('approved')">Approve</Button>
            <Button size="sm" variant="secondary" :loading="processing === 'rejected'" :disabled="processing !== null" @click="decide('rejected')">Reject</Button>
          </div>
          <a :href="approvalLink(request.id)" class="text-sm font-medium text-blue-600 hover:underline dark:text-blue-400">Open approval</a>
        </div>
      </article>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { ApiError } from '@/api/errors'
import ApprovalProgress from '@/areas/work/ApprovalProgress.vue'
import { useApprovalDecision } from '@/areas/work/mutations'
import { workKeys } from '@/areas/work/queries'
import Button from '@/components/shared/Button.vue'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime } from '@/session/runtime'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import { useApprovalLink } from './useTaskLink'
import type { ApprovalRequest, User } from './types'

const props = defineProps<{ request: ApprovalRequest; author: User }>()
const approvalLink = useApprovalLink()
const timestamp = computed(() => new Date(props.request.created_at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }))
const icons: Record<string, string> = { budget: 'ph:wallet', access: 'ph:key', spawn: 'ph:rocket', action: 'ph:lightning' }
const typeIcon = computed(() => icons[props.request.type] ?? 'ph:question')
const currency = new Intl.NumberFormat(undefined, { style: 'currency', currency: 'USD' })
const { mutateAsync } = useApprovalDecision()
const { id } = useCurrentWorkspace()
const { queries } = useRuntime()
const toast = useToast()
const processing = ref<'approved' | 'rejected' | null>(null)

async function decide(decision: 'approved' | 'rejected') {
  if (processing.value || !id.value) return
  const workspace = id.value
  processing.value = decision
  try {
    await mutateAsync({ approval: props.request.id, decision })
  } catch (error) {
    toast.error('Could not update approval', error instanceof Error ? error.message : undefined)
    if (error instanceof ApiError && error.status === 409) {
      // Another approver won the race. Refresh both the card and Work's caches.
      await queries.invalidateQueries({ queryKey: workKeys.approvals(workspace) })
    }
  } finally {
    processing.value = null
  }
}
</script>
