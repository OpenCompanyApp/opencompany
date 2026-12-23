<template>
  <section class="relative flex h-full min-w-0 flex-1 flex-col bg-white dark:bg-neutral-950">
    <header class="flex h-14 shrink-0 items-center justify-between gap-3 border-b border-neutral-200 px-4 dark:border-neutral-800">
      <div class="flex min-w-0 items-center gap-3">
        <button
          type="button"
          class="inline-flex h-9 w-9 items-center justify-center rounded-lg text-neutral-500 transition-colors hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-300 dark:hover:bg-neutral-800 dark:hover:text-white"
          :title="isMobile || sidebarCollapsed ? 'Show conversations' : 'Hide conversations'"
          @click="$emit('toggleSidebar')"
        >
          <Icon name="ph:sidebar-simple" class="h-5 w-5" />
        </button>
        <SharedAgentAvatar v-if="agent" :user="agent" size="sm" :show-status="true" class="shrink-0" />
        <div v-else-if="channelIcon" class="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-neutral-100 text-neutral-500 dark:bg-neutral-900 dark:text-neutral-300">
          <Icon :name="channelIcon" class="h-4 w-4" />
        </div>
        <div class="min-w-0">
          <h1 class="truncate text-sm font-semibold text-neutral-950 dark:text-white">{{ title }}</h1>
          <p class="truncate text-xs text-neutral-500 dark:text-neutral-400">{{ subtitle }}</p>
        </div>
      </div>

      <div class="flex items-center gap-1">
        <button
          type="button"
          class="inline-flex h-9 items-center gap-1.5 rounded-xl px-3 text-sm text-neutral-600 transition-colors hover:bg-neutral-100 hover:text-neutral-950 dark:text-neutral-300 dark:hover:bg-neutral-800 dark:hover:text-white"
          @click="$emit('refresh')"
        >
          <Icon name="ph:arrow-clockwise" class="h-4 w-4" />
          <span class="hidden sm:inline">Refresh</span>
        </button>
      </div>
    </header>

    <p v-if="linkError" role="alert" class="px-4 pt-3 text-sm text-red-600 dark:text-red-400">{{ linkError }}</p>
    <div ref="scrollContainer" class="flex-1 overflow-y-auto">
      <!-- The empty state fills the view, so its wrapper needs a real height. -->
      <div ref="scrollContent" :class="{ 'h-full': !channel }">
        <p v-if="historyLoading" role="status" class="px-4 py-6 text-sm text-neutral-500 dark:text-neutral-400">Loading messages…</p>
        <div v-else-if="historyError" class="space-y-3 px-4 py-6 text-sm">
          <p role="alert" class="text-red-600 dark:text-red-400">{{ historyError }}</p>
          <Button size="sm" variant="secondary" @click="$emit('refresh')">Retry</Button>
        </div>
        <div v-else-if="!channel" class="mx-auto flex min-h-full max-w-3xl flex-col justify-center px-4 py-10">
          <EmptyState
            :agents="agents"
            :selected-agent-id="selectedAgentId"
            :notice="emptyStateNotice"
            @update:selected-agent-id="$emit('update:selectedAgentId', $event)"
            @prompt="prefillSuggestedPrompt"
          />
        </div>

        <template v-else>
          <div v-if="hasEarlier" class="flex justify-center p-3">
            <Button size="sm" variant="ghost" :loading="loadingEarlier" @click="loadEarlier">Load earlier messages</Button>
          </div>
          <div v-if="messages.length === 0 && !hasRuntimeActivity && isAssistantChannel" class="mx-auto flex min-h-[calc(100vh-18rem)] max-w-3xl flex-col justify-center px-4 py-10">
            <EmptyState
              :agents="agents"
              :selected-agent-id="agent?.id ?? selectedAgentId"
              :notice="emptyStateNotice"
              @update:selected-agent-id="$emit('update:selectedAgentId', $event)"
              @prompt="prefillSuggestedPrompt"
            />
          </div>
          <div v-else-if="messages.length === 0 && !hasRuntimeActivity" class="mx-auto flex min-h-[calc(100vh-18rem)] max-w-3xl flex-col items-center justify-center px-4 py-10 text-center">
            <div class="mb-4 flex h-12 w-12 items-center justify-center rounded-xl bg-neutral-100 text-neutral-500 dark:bg-neutral-900 dark:text-neutral-300">
              <Icon :name="channelIcon ?? 'ph:chat-circle'" class="h-6 w-6" />
            </div>
            <h2 class="text-2xl font-semibold tracking-normal text-neutral-950 dark:text-white">Start the conversation</h2>
            <p class="mt-2 max-w-md text-sm leading-6 text-neutral-500 dark:text-neutral-400">
              Messages, files, and replies stay in this same OpenCompany chat surface.
            </p>
          </div>
          <div v-else-if="messages.length === 0" class="mx-auto w-full max-w-3xl px-4 py-6">
            <div class="flex items-center gap-3 rounded-lg border border-neutral-200 bg-neutral-50 px-4 py-3 dark:border-neutral-800 dark:bg-neutral-900/70">
              <div class="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-white text-neutral-500 shadow-sm dark:bg-neutral-950 dark:text-neutral-300">
                <Icon name="ph:sparkle" class="h-5 w-5" />
              </div>
              <div class="min-w-0">
                <p class="text-sm font-semibold text-neutral-950 dark:text-white">Runtime activity</p>
                <p class="text-sm text-neutral-600 dark:text-neutral-300">
                  {{ agent?.name ?? 'The assistant' }} is working before the first visible chat response.
                </p>
              </div>
            </div>
          </div>

          <template v-else>
            <template v-for="item in conversationItems" :key="item.key">
              <AssistantMessage
                v-if="item.type === 'message'"
                :message="item.message"
                :data-message-id="item.message.id"
                :class="{ 'bg-neutral-100 dark:bg-neutral-900': item.message.id === linkedMessageId }"
                :current-user-id="currentUserId"
                @retry="$emit('retry', item.message)"
              />
              <ThinkingPanel
                v-else
                :task="item.task"
              />
            </template>
          </template>

          <div v-if="approvals.length" class="mx-auto w-full max-w-3xl space-y-3 px-4 py-4">
            <div class="flex items-center gap-2 text-xs font-semibold uppercase tracking-wide text-neutral-500 dark:text-neutral-400">
              <Icon name="ph:shield-check" class="h-4 w-4" />
              Approval queue
            </div>
            <ChatApprovalCard
              v-for="approval in approvals"
              :key="approval.id"
              :request="approval"
              :author="approval.requester ?? agent ?? fallbackAgent"
            />
          </div>

          <ThinkingPanel v-if="messages.length === 0" :tasks="tasks" />
        </template>
      </div>
    </div>

    <AssistantStatusPanel
      v-if="statusPanelOpen"
      :status="workspaceStatus ?? null"
      :loading="workspaceStatusLoading"
      :error="workspaceStatusError"
      :last-refreshed-at="workspaceStatusLastRefreshedAt"
      :current-agent="agent"
      :current-task="currentTask"
      :current-channel="channel"
      :tasks="tasks"
      :approvals="approvals"
      @refresh="$emit('refreshStatus')"
      @dismiss="$emit('closeStatus')"
    />

    <p v-if="typingNames?.length" role="status" class="px-4 pb-1 text-xs text-neutral-500 dark:text-neutral-400">
      {{ typingNames.join(', ') }} {{ typingNames.length === 1 ? 'is' : 'are' }} typing…
    </p>
    <PromptComposer
      :agents="agents"
      :selected-agent-id="agent?.id ?? selectedAgentId"
      :disabled="!channel && !selectedAgentId"
      :running="isRunning"
      :placeholder="composerPlaceholder"
      :error="composerError"
      :show-agent-picker="!channel || isAssistantChannel"
      :show-ai-actions="!channel || isAssistantChannel"
      :model-value="composerDraft"
      :focus-request-key="composerFocusRequestKey"
      @update:selected-agent-id="$emit('update:selectedAgentId', $event)"
      @update:model-value="$emit('update:composerDraft', $event)"
      @send="(content, attachments) => $emit('send', content, attachments)"
      @stop="$emit('stop')"
      @compact="$emit('compact')"
      @status="$emit('status')"
    />
  </section>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import Button from '@/components/shared/Button.vue'
import Icon from '@/components/shared/Icon.vue'
import SharedAgentAvatar from '@/components/shared/AgentAvatar.vue'
import ChatApprovalCard from '@/areas/chat/ApprovalCard.vue'
import AssistantMessage from '@/areas/chat/assistant/AssistantMessage.vue'
import AssistantStatusPanel from '@/areas/chat/assistant/AssistantStatusPanel.vue'
import PromptComposer, { type ComposerAttachment } from '@/areas/chat/assistant/PromptComposer.vue'
import ThinkingPanel from '@/areas/chat/assistant/ThinkingPanel.vue'
import EmptyState from '@/areas/chat/assistant/EmptyState.vue'
import { useFollowNewest } from '@/areas/chat/useFollowNewest'
import type { AgentTask, ApprovalRequest, Channel, Message, User, WorkspaceStatus } from '@/areas/chat/types'

const props = defineProps<{
  channel: Channel | null
  messages: Message[]
  tasks: AgentTask[]
  approvals: ApprovalRequest[]
  agents: User[]
  currentUserId: string
  selectedAgentId?: string
  isAssistantChannel: boolean
  isMobile?: boolean
  sidebarCollapsed?: boolean
  statusPanelOpen?: boolean
  workspaceStatus?: WorkspaceStatus | null
  workspaceStatusLoading?: boolean
  workspaceStatusError?: string | null
  workspaceStatusLastRefreshedAt?: Date | string | null
  composerError?: string | null
  composerDraft?: string
  composerFocusRequestKey?: number
  emptyStateNotice?: string | null
  historyLoading?: boolean
  historyError?: string
  linkedMessageId?: string
  linkError?: string
  hasEarlier?: boolean
  loadingEarlier?: boolean
  typingNames?: string[]
}>()

const emit = defineEmits<{
  send: [content: string, attachments: ComposerAttachment[]]
  retry: [message: Message]
  stop: []
  compact: []
  status: []
  prefill: [prompt: string]
  refresh: []
  refreshStatus: []
  closeStatus: []
  toggleSidebar: []
  'update:selectedAgentId': [agentId: string]
  'update:composerDraft': [value: string]
  earlier: []
}>()

const scrollContainer = ref<HTMLElement | null>(null)
const scrollContent = ref<HTMLElement | null>(null)
const newest = useFollowNewest(scrollContainer, scrollContent)

const agent = computed(() => {
  const channelAgent = props.channel?.members?.find(member => member.type === 'agent') ?? null
  if (channelAgent) return channelAgent
  if (!props.channel) return props.agents.find(agent => agent.id === props.selectedAgentId) ?? null
  return null
})
const otherMember = computed(() => props.channel?.members?.find(member => member.id !== props.currentUserId && member.type !== 'agent') ?? null)
const fallbackAgent = computed<User>(() => agent.value ?? props.agents[0] ?? { id: 'system', name: 'OpenCompany', type: 'agent' } as User)
const title = computed(() => {
  if (!props.channel) return 'New assistant chat'
  if (agent.value) return `Chat with ${agent.value.name}`
  if (props.channel.type === 'dm') return otherMember.value?.name ?? props.channel.name ?? 'Direct message'
  return props.channel.name ?? 'Channel'
})
const subtitle = computed(() => {
  if (props.channel && !props.isAssistantChannel) {
    if (props.channel.type === 'dm') return 'Direct message'
    const count = props.channel.members?.length ?? 0
    return `${props.channel.type === 'private' ? 'Private channel' : 'Channel'} · ${count} member${count === 1 ? '' : 's'}`
  }
  if (!agent.value) return 'Choose an agent and start with a prompt'
  if (agent.value.status === 'awaiting_approval') return 'Waiting for approval'
  if (agent.value.status === 'working') return 'Working with tools and workspace context'
  return `${agent.value.status ?? 'idle'} · workspace-aware assistant`
})
const isRunning = computed(() => props.tasks.some(task => ['pending', 'active'].includes(task.status)))
const currentTask = computed(() =>
  props.tasks.find(task => ['pending', 'active', 'paused'].includes(task.status)) ?? props.tasks[0] ?? null
)
const hasRuntimeActivity = computed(() => props.approvals.length > 0 || props.tasks.length > 0)
const conversationItems = computed(() => {
  const messageItems = props.messages
    .slice()
    .sort((a, b) => timestampMs(a.created_at) - timestampMs(b.created_at))
    .map(message => ({
      type: 'message' as const,
      key: `message-${message.id}`,
      message,
    }))

  const tasksByTrigger = new Map<string, AgentTask[]>()
  const unanchoredTasks: AgentTask[] = []

  for (const task of props.tasks) {
    const triggerMessageId = task.trigger_message_id
    if (triggerMessageId) {
      const bucket = tasksByTrigger.get(triggerMessageId) ?? []
      bucket.push(task)
      tasksByTrigger.set(triggerMessageId, bucket)
    } else if (['pending', 'active', 'paused'].includes(task.status)) {
      unanchoredTasks.push(task)
    }
  }

  const items: Array<
    | { type: 'message'; key: string; message: Message }
    | { type: 'task'; key: string; task: AgentTask }
  > = []

  for (const item of messageItems) {
    items.push(item)

    // Chat response tasks belong directly after the user message that spawned
    // them. That keeps tool calls and runtime steps in the same chronological
    // position the model executed them: after the request, before the answer.
    const anchoredTasks = tasksByTrigger.get(item.message.id) ?? []
    anchoredTasks
      .slice()
      .sort(compareTasks)
      .forEach(task => items.push({
        type: 'task',
        key: `task-${task.id}`,
        task,
      }))
  }

  const anchoredIds = new Set(Array.from(tasksByTrigger.values()).flat().map(task => task.id))
  for (const task of unanchoredTasks.filter(task => !anchoredIds.has(task.id)).sort(compareTasks)) {
    items.push({
      type: 'task',
      key: `task-${task.id}`,
      task,
    })
  }

  return items
})
const channelIcon = computed(() => {
  if (!props.channel) return null
  if (props.channel.type === 'dm') return 'ph:chat-circle'
  if (props.channel.type === 'private') return 'ph:lock-simple'
  return 'ph:hash'
})
const composerPlaceholder = computed(() => {
  if ((!props.channel || props.isAssistantChannel) && agent.value) return `Ask ${agent.value.name}...`
  if (props.channel?.type === 'dm') return `Message ${otherMember.value?.name ?? 'this DM'}...`
  if (props.channel) return `Message #${props.channel.name ?? 'channel'}...`
  return 'Ask OpenCompany anything...'
})

let earlierAnchor: { top: number; height: number } | null = null

function loadEarlier() {
  const view = scrollContainer.value
  if (view) earlierAnchor = { top: view.scrollTop, height: view.scrollHeight }
  emit('earlier')
}

watch(() => props.loadingEarlier, loading => {
  if (!loading) earlierAnchor = null
}, { flush: 'post' })

// Jump after the history renders. Once positioned, later realtime frames
// must not pull the reader back to the newest message.
watch(() => !props.historyLoading && props.linkedMessageId && props.messages.some(message => message.id === props.linkedMessageId)
  ? props.linkedMessageId : undefined, id => {
  if (!id) return
  newest.release()
  scrollContainer.value?.querySelector(`[data-message-id="${CSS.escape(id)}"]`)?.scrollIntoView({ block: 'center' })
}, { flush: 'post', immediate: true })

watch(() => [props.channel?.id, props.messages.at(-1)?.id, props.messages.at(-1)?.content, props.messages.length], () => {
  const view = scrollContainer.value
  if (!view) return
  const anchor = earlierAnchor
  if (anchor) earlierAnchor = null
  nextTick(() => {
    if (anchor) view.scrollTop = anchor.top + view.scrollHeight - anchor.height
    else if (!props.linkedMessageId) newest.follow()
  })
})

const prefillSuggestedPrompt = (prompt: string) => {
  emit('prefill', prompt)
}

const timestampMs = (value: Date | string | undefined) => {
  if (!value) return 0
  const parsed = new Date(value).getTime()
  return Number.isNaN(parsed) ? 0 : parsed
}

const taskStartMs = (task: AgentTask) =>
  timestampMs(task.started_at ?? task.created_at ?? task.updated_at)

const compareTasks = (a: AgentTask, b: AgentTask) => taskStartMs(a) - taskStartMs(b)
</script>
