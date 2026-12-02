<template>
  <div class="flex h-full min-h-0 flex-col">
    <div v-if="channelsQuery.isPending.value || participantsQuery.isPending.value" role="status" class="p-6 text-sm text-neutral-500 dark:text-neutral-400">
      Loading conversations…
    </div>
    <div v-else-if="channelsQuery.isError.value || participantsQuery.isError.value" class="space-y-3 p-6">
      <p role="alert" class="text-sm text-red-600 dark:text-red-400">Conversations could not be loaded.</p>
      <Button variant="secondary" size="sm" @click="refresh">Retry</Button>
    </div>
    <AssistantChatShell
      v-else
      class="flex-1"
      :channels="channels"
      :selected-channel="selectedChannel"
      :messages="messages"
      :tasks="tasks"
      :approvals="approvals"
      :agents="agents"
      :current-user-id="currentUserId"
      :selected-agent-id="selectedAgentId"
      :is-mobile="isMobile"
      :is-assistant-channel="isAssistant"
      :status-panel-open="statusPanelOpen"
      :workspace-status="workspaceStatus.data.value ?? null"
      :workspace-status-loading="workspaceStatus.isFetching.value"
      :workspace-status-error="workspaceStatus.error.value?.message"
      :workspace-status-last-refreshed-at="workspaceStatus.dataUpdatedAt.value ? new Date(workspaceStatus.dataUpdatedAt.value) : null"
      :composer-error="composerError"
      :composer-focus-request-key="focusRequest"
      :empty-state-notice="emptyStateNotice"
      :history-loading="!!selectedId && (history.isPending.value || locatingMessage)"
      :linked-message-id="linkedMessage"
      :link-error="messageLinkError"
      :history-error="history.error.value?.message"
      :has-earlier="history.hasNextPage.value"
      :loading-earlier="history.isFetchingNextPage.value"
      :typing-names="typingNames"
      v-model:composer-draft="composerDraft"
      @select-channel="chooseChannel"
      @new-agent-chat="newAssistantChat"
      @create-channel="createChannelOpen = true"
      @create-dm="createDmOpen = true"
      @send="send"
      @retry="message => send(`Please retry this response and improve it:\n\n${message.content}`)"
      @stop="stop"
      @compact="send('/compact')"
      @status="statusPanelOpen = !statusPanelOpen"
      @prefill="prefill"
      @refresh="refresh"
      @earlier="history.fetchNextPage()"
      @refresh-status="workspaceStatus.refetch()"
      @close-status="statusPanelOpen = false"
      @update:selected-agent-id="selectedAgentId = $event"
    />
    <CreateChannelModal v-model:open="createChannelOpen" @channel-created="select" />
    <CreateDmModal v-model:open="createDmOpen" @dm-created="select" />
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { InfiniteData } from '@tanstack/vue-query'
import { isUnavailableResource } from '@/api/errors'
import type { components } from '@/api/schema'
import Button from '@/components/shared/Button.vue'
import { useIsMobile } from '@/composables/useMediaQuery'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime, useSession } from '@/session/runtime'
import CreateChannelModal from './CreateChannelModal.vue'
import CreateDmModal from './CreateDmModal.vue'
import AssistantChatShell from './assistant/AssistantChatShell.vue'
import type { ComposerAttachment } from './assistant/PromptComposer.vue'
import { chatKeys, useChatApprovalCards, useChatChannels, useChatHistory, useChatMessage, useChatParticipants, useChatResponseTasks, useChatStatus } from './queries'
import { useChatMutations, useOpenChatDm } from './mutations'
import { asChannel, asMessage, asUser, type Channel, type Message, type User } from './types'
import { useChatRealtime } from './useChatRealtime'

const route = useRoute()
const router = useRouter()
const isMobile = useIsMobile()
const { id: workspace } = useCurrentWorkspace()
const { data: session } = useSession()
const { queries } = useRuntime()
const currentUserId = computed(() => session.value?.user.id ?? '')
const selectedId = ref<string>()
const selectedAgentId = ref('')
const draftConversation = ref(false)
const createChannelOpen = ref(false)
const createDmOpen = ref(false)
const statusPanelOpen = ref(false)
const composerDraft = ref('')
const composerError = ref<string | null>(null)
const emptyStateNotice = ref<string | null>(null)
const focusRequest = ref(0)
const sending = ref(false)

const channelsQuery = useChatChannels(workspace)
const participantsQuery = useChatParticipants(workspace)
const history = useChatHistory(workspace, selectedId)
// Resolve the target directly before paging so a bad link never reads the
// entire history. Use the same history cache to display a valid target in context.
const linkedMessage = computed(() => queryId(route.query.message))
const messageTarget = useChatMessage(workspace, selectedId, linkedMessage)
const locatingMessage = ref(false)
const messageLinkError = computed(() => {
  const error = messageTarget.error.value
  if (isUnavailableResource(error)) return 'Message not found.'
  if (error) return 'Could not load the linked message.'
  if (history.isFetchNextPageError.value && linkedMessage.value && !linkedMessageLoaded.value) {
    return 'Could not load the linked message in conversation history.'
  }
  if (messageTarget.isSuccess.value && history.isSuccess.value
    && !history.hasNextPage.value && !linkedMessageLoaded.value) return 'Message not found.'
  return undefined
})
const workspaceStatus = useChatStatus(workspace, selectedId, statusPanelOpen)
const channels = computed(() => (channelsQuery.data.value ?? []).map(asChannel))
const people = computed(() => (participantsQuery.data.value ?? []).map(asUser))
const agents = computed(() => people.value.filter(person => person.type === 'agent'))
const selectedChannel = computed(() => channels.value.find(channel => channel.id === selectedId.value) ?? null)
const assistant = (channel: Channel) => channel.type === 'dm' && channel.members.some(member => member.type === 'agent')
const isAssistant = computed(() => selectedChannel.value !== null && assistant(selectedChannel.value))
const taskChannel = computed(() => isAssistant.value ? selectedId.value : undefined)
const responses = useChatResponseTasks(workspace, taskChannel)
const tasks = computed(() => (responses.data.value?.data ?? []).map(task => ({
  ...task,
  agent: task.agent && asUser(task.agent),
})))
const approvalCards = useChatApprovalCards(workspace, selectedId)
const approvals = computed(() => (approvalCards.data.value ?? []).map(approval => ({
  ...approval,
  requester: approval.requester && asUser(approval.requester),
})))
const chat = useChatMutations()
const { mutateAsync: openDm } = useOpenChatDm()
const { streams, typing } = useChatRealtime(workspace, selectedId, currentUserId)
const typingNames = computed(() => people.value.filter(person => typing.value.has(person.id)).map(person => person.name))

type MessagePage = components['schemas']['ChatMessagePage']
const localMessages = shallowRef<Array<{ workspace: string; message: Message }>>([])
const messages = computed(() => {
  const available = new Map<string, Message>()
  for (const page of history.data.value?.pages ?? []) {
    for (const message of page.data) available.set(message.id, asMessage(message))
  }
  for (const local of localMessages.value) {
    if (local.workspace === workspace.value && local.message.channel_id === selectedId.value) {
      available.set(local.message.id, local.message)
    }
  }

  const delivered = new Set(Array.from(available.values(), message => message.run_id).filter(Boolean))
  for (const stream of streams.value.values()) {
    if (stream.channelId === selectedId.value && !delivered.has(stream.runId)) {
      const agent = agents.value.find(person => person.id === stream.agentId) ?? null
      available.set(stream.id, {
        ...localMessage(stream.channelId, stream.text, agent),
        id: stream.id,
        run_id: stream.runId,
        created_at: stream.createdAt,
        streaming: stream.streaming,
      })
    }
  }
  return Array.from(available.values()).sort((a, b) => a.created_at.localeCompare(b.created_at) || a.id.localeCompare(b.id))
})

const linkedMessageLoaded = computed(() => !!linkedMessage.value && !!history.data.value?.pages
  .some(page => page.data.some(message => message.id === linkedMessage.value)))

watch([
  linkedMessage, selectedId, workspace, () => messageTarget.data.value?.id,
  messageTarget.isPending, linkedMessageLoaded, history.isFetching, history.hasNextPage, history.isFetchNextPageError,
], ([message, channel, workspaceId, target, pending, loaded, fetching, hasEarlier, failed]) => {
  locatingMessage.value = !!(message && channel && workspaceId && !loaded
    && (pending || (target === message && hasEarlier && !failed)))
  if (locatingMessage.value && target === message && !fetching) void history.fetchNextPage()
}, { immediate: true })

let draftSequence = 0
function localMessage(channel: string, content: string, author: User | null): Message {
  return {
    id: `local-${++draftSequence}`, channel_id: channel, author, content, created_at: new Date().toISOString(),
    reply_to_id: null, pinned_at: null, approval_id: null, run_id: null, attachments: [], reactions: [],
  }
}

function addLocal(workspaceId: string, message: Message) {
  localMessages.value = [...localMessages.value, { workspace: workspaceId, message }]
}

watch(workspace, () => {
  selectedId.value = undefined
  selectedAgentId.value = ''
  draftConversation.value = false
  composerDraft.value = ''
  composerError.value = null
  statusPanelOpen.value = false
  createChannelOpen.value = false
  createDmOpen.value = false
  localMessages.value = []
})

async function openConversation(workspaceId: string, participant: string) {
  const resource = await openDm({ workspace: workspaceId, participant })
  return resource.id
}

function queryId(value: unknown) {
  return typeof value === 'string' && value ? value : undefined
}

function select(channel: string) {
  draftConversation.value = false
  emptyStateNotice.value = null
  composerError.value = null
  selectedId.value = channel
  void router.push({ query: { ...route.query, channel, message: undefined, dm: undefined, agent: undefined, action: undefined } })
}

function chooseChannel(channel: Channel) {
  select(channel.id)
}

watch([
  workspace, () => queryId(route.query.channel), () => queryId(route.query.agent), () => queryId(route.query.dm),
  channelsQuery.isSuccess, participantsQuery.isSuccess,
], async ([workspaceId, channel, agent, dm, channelsReady, peopleReady], _, cleanup) => {
  if (!workspaceId || !channelsReady || !peopleReady) return
  let current = true
  cleanup(() => { current = false })

  emptyStateNotice.value = null
  composerError.value = null
  if (channel) {
    draftConversation.value = false
    selectedId.value = channels.value.find(item => item.id === channel)?.id
    if (!selectedId.value) emptyStateNotice.value = 'Conversation not found.'
    return
  }

  const target = agent ?? dm
  if (target) {
    selectedId.value = undefined
    draftConversation.value = false
    selectedAgentId.value = ''
    if (agent && !agents.value.some(item => item.id === agent)) {
      emptyStateNotice.value = 'Agent not found.'
      return
    }

    try {
      const opened = await openConversation(workspaceId, target)
      if (current) {
        // Replace the resolver URL so reloads open the same channel without a write.
        await router.replace({ query: { ...route.query, channel: opened, dm: undefined, agent: undefined } })
      }
    } catch (error) {
      if (current) emptyStateNotice.value = isUnavailableResource(error)
        ? 'Conversation not found.' : 'Conversation could not be opened.'
    }
    return
  }

  if (!draftConversation.value) selectedId.value = (channels.value.find(assistant) ?? channels.value[0])?.id
  if (!selectedAgentId.value) selectedAgentId.value = agents.value[0]?.id ?? ''
}, { immediate: true })

watch(() => route.query.action, action => {
  if (action !== 'new-channel') return
  createChannelOpen.value = true
  void router.replace({ query: { ...route.query, action: undefined } })
}, { immediate: true })

watch(selectedChannel, (channel, previous) => {
  if (channel?.id === previous?.id || !channel || !workspace.value) return
  const agent = channel.members.find(member => member.type === 'agent')
  if (agent) selectedAgentId.value = agent.id
  void chat.markRead({ workspace: workspace.value, channel: channel.id }).catch(() => undefined)
})

function newAssistantChat(agent: string) {
  selectedAgentId.value = agent
  selectedId.value = undefined
  draftConversation.value = true
  emptyStateNotice.value = null
  composerError.value = null
  focusRequest.value++
  void router.push({ query: { ...route.query, channel: undefined, message: undefined, agent: undefined, dm: undefined } })
}

function prefill(content: string) {
  composerDraft.value = content
  composerError.value = null
  focusRequest.value++
}

function refresh() {
  void channelsQuery.refetch()
  void participantsQuery.refetch()
  if (selectedId.value) void history.refetch()
  if (taskChannel.value) {
    void responses.refetch()
    void approvalCards.refetch()
  }
}

async function send(content: string, attachments: ComposerAttachment[] = []) {
  const workspaceId = workspace.value
  if (!workspaceId || sending.value) return
  sending.value = true
  composerError.value = null
  let pending: Message | undefined
  try {
    let channel = selectedId.value
    if (!channel && selectedAgentId.value) {
      channel = await openConversation(workspaceId, selectedAgentId.value)
      if (workspace.value === workspaceId) select(channel)
    }
    if (!channel) throw new Error('Choose a conversation before sending.')
    const path = { workspace: workspaceId, channel }

    if (content.trim() === '/status') {
      statusPanelOpen.value = true
      return
    }
    if (content.trim() === '/compact') {
      const { results } = await chat.compact(path)
      const summary = results.length === 0 ? 'Nothing to compact (fewer than 5 messages).' : results.map(result =>
        `**${result.agent}**: ${result.messages_summarized} messages compacted (${result.tokens_before} → ${result.tokens_after} tokens)`,
      ).join('\n')
      addLocal(workspaceId, localMessage(channel, `🗜️ ${summary}`, { id: 'system', name: 'System' }))
      return
    }

    const uploaded = await Promise.all(attachments.map(item => chat.upload(path, item.file)))
    const user = session.value?.user
    pending = localMessage(channel, content, user ? { id: user.id, name: user.name, type: 'human' } : null)
    addLocal(workspaceId, pending)

    const message = await chat.postMessage({
      path,
      body: { content, attachment_ids: uploaded.map(item => item.id) },
    })
    queries.setQueryData<InfiniteData<MessagePage>>(chatKeys.messages(workspaceId, channel), prior => {
      if (!prior || prior.pages.some(page => page.data.some(item => item.id === message.id))) return prior
      const [first, ...others] = prior.pages
      return first ? { ...prior, pages: [{ ...first, data: [message, ...first.data] }, ...others] } : prior
    })
  } catch (error) {
    if (workspace.value === workspaceId) {
      composerError.value = error instanceof Error ? error.message : 'Message failed to send. Try again.'
      if (!composerDraft.value) composerDraft.value = content
    }
  } finally {
    if (pending) localMessages.value = localMessages.value.filter(item => item.message.id !== pending?.id)
    sending.value = false
  }
}

async function stop() {
  const task = tasks.value.find(item => ['pending', 'active', 'paused'].includes(item.status))
  if (!task || !workspace.value || !selectedId.value) return
  try {
    await chat.stopResponse({ workspace: workspace.value, channel: selectedId.value, task: task.id })
  } catch (error) {
    composerError.value = error instanceof Error ? error.message : 'Response could not be stopped.'
  }
}

function escape(event: KeyboardEvent) {
  if (event.key === 'Escape') statusPanelOpen.value = false
}

onMounted(() => window.addEventListener('keydown', escape))
onUnmounted(() => window.removeEventListener('keydown', escape))

let typingTimer: number | undefined
let lastTyping = 0
let typingScope: { workspace: string; channel: string } | undefined
function stopTyping() {
  clearTimeout(typingTimer)
  if (typingScope) void chat.setTyping(typingScope, false).catch(() => undefined)
  typingScope = undefined
  lastTyping = 0
}
watch([workspace, selectedId], stopTyping)
watch(composerDraft, value => {
  if (!workspace.value || !selectedId.value || !value.trim()) return stopTyping()
  const scope = { workspace: workspace.value, channel: selectedId.value }
  if (Date.now() - lastTyping > 2500) {
    lastTyping = Date.now()
    typingScope = scope
    void chat.setTyping(scope, true).catch(() => undefined)
  }
  clearTimeout(typingTimer)
  typingTimer = window.setTimeout(stopTyping, 3000)
})
onUnmounted(stopTyping)
</script>
