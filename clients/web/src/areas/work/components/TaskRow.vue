<template>
  <div
    :class="[
      'flex items-center gap-2 md:gap-3 h-10 cursor-pointer hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors',
      depth > 0 && 'bg-neutral-50/40 dark:bg-neutral-800/20'
    ]"
    :style="{ paddingLeft: `${16 + depth * 20}px`, paddingRight: '16px' }"
    @click="router.push({ name: 'task', params: { id: task.id } })"
  >
    <!-- Collapse/expand toggle for parent tasks -->
    <button
      v-if="task.subtask_count > 0"
      class="w-4 h-4 flex items-center justify-center shrink-0 rounded hover:bg-neutral-200 dark:hover:bg-neutral-700 transition-colors"
      :aria-expanded="!collapsed"
      :aria-label="collapsed ? 'Show subtasks' : 'Hide subtasks'"
      @click.stop="collapsed = !collapsed"
    >
      <Icon
        :name="collapsed ? 'ph:caret-right' : 'ph:caret-down'"
        class="w-3 h-3 text-neutral-400"
      />
    </button>
    <span v-else class="w-4 shrink-0" />

    <!-- Status dot -->
    <span :class="['w-2 h-2 rounded-full shrink-0', statusDots[task.status]]" />

    <!-- Nesting arrows + Title -->
    <span class="flex-1 min-w-0 text-sm text-neutral-900 dark:text-white truncate flex items-center gap-0.5">
      <Icon
        v-for="i in depth"
        :key="i"
        name="ph:arrow-bend-down-right"
        class="w-3.5 h-3.5 text-indigo-400/60 shrink-0"
      />
      <RouterLink :to="{ name: 'task', params: { id: task.id } }" class="truncate" :class="depth > 0 && 'ml-0.5'" @click.stop>
        {{ task.title }}
      </RouterLink>
      <span v-if="task.subtask_count > 0" class="ml-1 flex items-center gap-0.5 text-xs text-indigo-400/80 shrink-0" :title="`${task.subtask_count} subtask${task.subtask_count > 1 ? 's' : ''}`">
        <Icon name="ph:tree-structure" class="w-3 h-3" />
        {{ task.subtask_count }}
      </span>
    </span>

    <!-- Agent (with delegation flow for delegated tasks) -->
    <div class="w-32 hidden md:flex items-center gap-1 shrink-0">
      <template v-if="['agent_delegation', 'agent_ask', 'agent_notify'].includes(task.source ?? '') && task.requester && task.agent">
        <AgentAvatar :user="avatarUser(task.requester)" size="xs" :show-status="false" />
        <Icon name="ph:arrow-right" class="w-3 h-3 text-neutral-400 shrink-0" />
        <AgentAvatar :user="avatarUser(task.agent)" size="xs" :show-status="false" />
        <span class="text-xs text-neutral-600 dark:text-neutral-400 truncate">{{ task.agent.name }}</span>
      </template>
      <template v-else-if="task.agent">
        <AgentAvatar :user="avatarUser(task.agent)" size="xs" :show-status="false" />
        <span class="text-xs text-neutral-600 dark:text-neutral-400 truncate">{{ task.agent.name }}</span>
      </template>
      <span v-else class="text-xs text-neutral-400">—</span>
    </div>

    <!-- Source icon -->
    <div class="w-16 hidden sm:flex items-center justify-center shrink-0">
      <Icon
        v-if="task.source === 'chat'"
        name="ph:chat-circle"
        class="w-4 h-4 text-neutral-400"
        title="Chat"
      />
      <Icon
        v-else-if="task.source === 'routine'"
        name="ph:lightning"
        class="w-4 h-4 text-neutral-400"
        title="Routine"
      />
      <Icon
        v-else-if="task.source === 'agent_delegation'"
        name="ph:users-three"
        class="w-4 h-4 text-indigo-400"
        title="Delegation"
      />
      <Icon
        v-else-if="task.source === 'agent_ask'"
        name="ph:question"
        class="w-4 h-4 text-indigo-400"
        title="Agent Ask"
      />
      <Icon
        v-else-if="task.source === 'agent_notify'"
        name="ph:megaphone"
        class="w-4 h-4 text-amber-400"
        title="Notification"
      />
      <Icon
        v-else
        name="ph:hand"
        class="w-4 h-4 text-neutral-400"
        title="Manual"
      />
    </div>

    <!-- Steps count -->
    <div class="w-16 hidden sm:flex items-center justify-center shrink-0">
      <span v-if="task.step_count > 0" class="text-xs text-neutral-500 dark:text-neutral-400">
        {{ task.completed_step_count }}/{{ task.step_count }}
      </span>
      <span v-else class="text-xs text-neutral-400">—</span>
    </div>

    <!-- Time ago -->
    <span class="w-20 text-right text-xs text-neutral-400 shrink-0">
      {{ timeAgo(task.created_at) }}
    </span>
  </div>
  <template v-if="!collapsed && task.subtask_count">
    <TaskRow v-for="child in children" :key="child.id" :task="child" :depth="depth + 1" />
    <div v-if="loading" class="px-8 py-2 text-xs text-neutral-500" role="status">Loading subtasks…</div>
    <div v-if="error" class="px-8 py-2 text-xs text-red-600 dark:text-red-400" role="alert">
      {{ error.message }} <button type="button" class="underline" @click="refetch()">Retry</button>
    </div>
    <button v-else-if="hasNextPage" type="button" class="px-8 py-2 text-xs text-neutral-500 hover:underline"
      :disabled="isFetchingNextPage" @click="fetchNextPage()">Load more subtasks</button>
  </template>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import { useSubtasks } from '../queries'
import { avatarUser, type Task } from '../types'

const props = withDefaults(defineProps<{ task: Task; depth?: number; initiallyExpanded?: boolean }>(), { depth: 0 })
const router = useRouter()
const collapsed = ref(!props.initiallyExpanded)
const { data, isLoading: loading, error, refetch, hasNextPage, fetchNextPage, isFetchingNextPage } =
  useSubtasks(() => props.task.id, () => !collapsed.value && props.task.subtask_count > 0)
const children = computed(() => data.value?.pages.flatMap(page => page.data) ?? [])

const statusDots: Record<Task['status'], string> = {
  pending: 'bg-neutral-400',
  active: 'bg-blue-500 animate-pulse',
  paused: 'bg-amber-500',
  completed: 'bg-green-500',
  failed: 'bg-red-500',
  cancelled: 'bg-neutral-400',
}

const timeAgo = (date: string | null) => {
  if (!date) return '—'
  const d = new Date(date)
  const now = new Date()
  const seconds = Math.floor((now.getTime() - d.getTime()) / 1000)

  if (seconds < 60) return 'just now'
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${minutes}m ago`
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return `${hours}h ago`
  const days = Math.floor(hours / 24)
  if (days < 7) return `${days}d ago`
  return d.toLocaleDateString()
}

</script>
