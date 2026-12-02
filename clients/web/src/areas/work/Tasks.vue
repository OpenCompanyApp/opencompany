<template>
  <div class="h-full flex flex-col">
    <!-- Header -->
    <header class="px-4 md:px-6 min-h-14 py-2 lg:py-0 border-b border-neutral-200 dark:border-neutral-700 flex flex-wrap lg:flex-nowrap items-center gap-x-4 gap-y-2 bg-white dark:bg-neutral-900 shrink-0">
      <div class="flex items-center gap-1">
        <span class="text-lg font-semibold text-neutral-900 dark:text-white">Tasks</span>
        <RouterLink
          :to="{ name: 'activity' }"
          class="px-2 py-1 text-sm font-medium text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-neutral-100 dark:hover:bg-neutral-800 rounded-md transition-colors"
        >
          Activity
        </RouterLink>
        <RouterLink
          :to="{ name: 'task-analytics' }"
          class="px-2 py-1 text-sm font-medium text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-neutral-100 dark:hover:bg-neutral-800 rounded-md transition-colors"
        >
          Analytics
        </RouterLink>
      </div>
      <span class="hidden md:inline-flex items-center gap-1 text-xs tabular-nums shrink-0" title="Total / Pending / Active / Done">
        <span class="text-neutral-500 dark:text-neutral-400">{{ taskCounts.total }}</span>
        <span class="text-neutral-300 dark:text-neutral-600">/</span>
        <span v-if="taskCounts.pending > 0" class="text-neutral-400 dark:text-neutral-500">{{ taskCounts.pending }}</span>
        <span v-if="taskCounts.pending > 0" class="text-neutral-300 dark:text-neutral-600">/</span>
        <span class="text-blue-500 dark:text-blue-400">{{ taskCounts.active }}</span>
        <span class="text-neutral-300 dark:text-neutral-600">/</span>
        <span class="text-green-500 dark:text-green-400">{{ taskCounts.completed }}</span>
      </span>
      <div class="ml-auto flex min-w-0 items-center gap-2">
        <SearchInput
          v-model="searchQuery"
          placeholder="Search tasks..."
          variant="ghost"
          size="sm"
          :full-width="false"
          :clearable="true"
          :debounce="300"
          class="w-36 lg:w-48 shrink-0"
        />
        <DropdownMenu side="bottom" align="end">
          <button class="inline-flex items-center gap-1.5 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-2.5 py-1.5 text-sm text-neutral-700 dark:text-neutral-300 hover:border-neutral-300 dark:hover:border-neutral-600 transition-colors shrink-0">
            <span v-if="currentFilter !== 'all'" :class="['w-2 h-2 rounded-full shrink-0', statusFilterDots[currentFilter]]" />
            <span>{{ activeStatusLabel }}</span>
            <Icon name="ph:caret-down" class="w-3 h-3 text-neutral-400" />
          </button>
          <template #content>
            <button
              v-for="filter in statusFilters"
              :key="filter.value"
              class="flex items-center gap-2 w-full px-2 py-1.5 text-sm rounded cursor-pointer outline-none select-none hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors"
              :class="currentFilter === filter.value ? 'text-neutral-900 dark:text-white font-medium' : 'text-neutral-600 dark:text-neutral-300'"
              @click="setStatus(filter.value)"
            >
              <span v-if="filter.dot" :class="['w-2 h-2 rounded-full shrink-0', filter.dot]" />
              <span v-else class="w-2" />
              <span>{{ filter.label }}</span>
            </button>
          </template>
        </DropdownMenu>
        <select
          v-model="agentFilter"
          class="hidden md:block bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-2.5 py-1.5 text-sm text-neutral-700 dark:text-neutral-300 outline-none focus:border-neutral-300 shrink-0"
        >
          <option value="">All agents</option>
          <option v-for="agent in agents" :key="agent.id" :value="agent.id">
            {{ agent.name }}
          </option>
        </select>
        <select
          v-model="sourceFilter"
          class="hidden lg:block bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-2.5 py-1.5 text-sm text-neutral-700 dark:text-neutral-300 outline-none focus:border-neutral-300 shrink-0"
        >
          <option value="">All sources</option>
          <option value="chat">Chat</option>
          <option value="manual">Manual</option>
          <option value="routine">Routine</option>
          <option value="agent_delegation">Delegation</option>
          <option value="agent_ask">Agent Ask</option>
          <option value="agent_notify">Notification</option>
        </select>
      </div>
    </header>

    <!-- Compact Task List -->
    <div class="flex-1 overflow-auto">
      <!-- Table Header -->
      <div class="sticky top-0 bg-neutral-50 dark:bg-neutral-800 border-b border-neutral-200 dark:border-neutral-700 px-4 md:px-6 z-10">
        <div class="flex items-center gap-3 h-8 text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider">
          <span class="w-4" />
          <span class="flex-1 min-w-0">Task</span>
          <span class="w-32 hidden md:block">Agent</span>
          <span class="w-16 text-center hidden sm:block">Source</span>
          <span class="w-16 text-center hidden sm:block">Steps</span>
          <span class="w-20 text-right">Time</span>
        </div>
      </div>

      <!-- Task Rows -->
      <div class="divide-y divide-neutral-100 dark:divide-neutral-800">
        <TaskRow v-for="task in tasks" :key="task.id" :task="task" :initially-expanded="task.id === firstParent" />
      </div>

      <div v-if="loading" class="flex justify-center py-12" role="status" aria-label="Loading tasks">
        <Icon name="ph:circle-notch" class="h-6 w-6 animate-spin text-neutral-400" />
      </div>
      <p v-else-if="error" class="p-6 text-sm text-red-600 dark:text-red-400" role="alert">
        {{ error.message }} <button type="button" class="underline" @click="refetch()">Retry</button>
      </p>
      <!-- Empty State -->
      <div v-if="!error && !loading && tasks.length === 0" class="text-center py-12">
        <Icon name="ph:briefcase" class="w-12 h-12 text-neutral-300 dark:text-neutral-600 mx-auto mb-3" />
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-1">
          {{ currentFilter === 'all' && !agentFilter && !sourceFilter && !searchQuery ? 'No tasks yet' : 'No tasks match the current filters' }}
        </h3>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          {{ currentFilter === 'all' && !agentFilter && !sourceFilter && !searchQuery ? 'Tasks will appear here when created via chat or routine.' : 'Try adjusting your filters.' }}
        </p>
      </div>
    </div>

    <!-- Pagination Bar -->
    <div
      v-if="tasks.length || cursor"
      class="shrink-0 border-t border-neutral-200 dark:border-neutral-700 bg-white dark:bg-neutral-900 px-4 md:px-6 py-2 flex items-center justify-between gap-4"
    >
      <!-- Left: showing range -->
      <span class="text-xs text-neutral-500 dark:text-neutral-400 whitespace-nowrap">
        Page {{ pageNumber }}
      </span>

      <div class="flex items-center gap-1">
        <button type="button" aria-label="Previous page" :disabled="!previousCursor || loading"
          class="px-2 py-1 text-xs rounded-md text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-30"
          @click="goToPage(previousCursor, -1)">
          <Icon name="ph:caret-left" class="w-3.5 h-3.5" />
        </button>
        <button type="button" aria-label="Next page" :disabled="!nextCursor || loading"
          class="px-2 py-1 text-xs rounded-md text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-30"
          @click="goToPage(nextCursor, 1)">
          <Icon name="ph:caret-right" class="w-3.5 h-3.5" />
        </button>
      </div>

      <!-- Right: per-page selector -->
      <select
        v-model.number="perPage"
        class="h-7 px-2 text-xs bg-neutral-100 dark:bg-neutral-800 border-0 rounded-md text-neutral-600 dark:text-neutral-300 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white cursor-pointer"
      >
        <option :value="25">25 / page</option>
        <option :value="50">50 / page</option>
        <option :value="100">100 / page</option>
      </select>
    </div>

  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import Icon from '@/components/shared/Icon.vue'
import SearchInput from '@/components/shared/SearchInput.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import TaskRow from './components/TaskRow.vue'
import { useTaskCounts, useTasks, useWorkActors } from './queries'

type StatusFilter = 'all' | 'pending' | 'active' | 'completed' | 'failed'
const statusFilters: { label: string; value: StatusFilter; dot?: string }[] = [
  { label: 'All statuses', value: 'all' },
  { label: 'Pending', value: 'pending', dot: 'bg-neutral-400' },
  { label: 'Active', value: 'active', dot: 'bg-blue-500' },
  { label: 'Completed', value: 'completed', dot: 'bg-green-500' },
  { label: 'Failed', value: 'failed', dot: 'bg-red-500' },
]
const statusFilterDots = { pending: 'bg-neutral-400', active: 'bg-blue-500', completed: 'bg-green-500', failed: 'bg-red-500' }
const statuses: Record<StatusFilter, string | undefined> = {
  all: undefined, pending: 'pending', active: 'active,paused', completed: 'completed,failed,cancelled', failed: 'failed',
}

const route = useRoute()
const router = useRouter()
const currentFilter = computed(() => statusFilters.find(filter => filter.value === route.query.status)?.value ?? 'all')

function setStatus(status: StatusFilter) {
  void router.push({ query: { ...route.query, status: status === 'all' ? undefined : status } })
}
const agentFilter = ref('')
const sourceFilter = ref('')
const searchQuery = ref('')
const perPage = ref(50)
const pageNumber = ref(1)
const cursor = ref<string>()
const { id } = useCurrentWorkspace()
watch(id, () => { agentFilter.value = '' }, { flush: 'sync' })

// A cursor belongs to one workspace, sort and set of filters.
watch([id, currentFilter, agentFilter, sourceFilter, searchQuery, perPage], () => {
  cursor.value = undefined
  pageNumber.value = 1
}, { flush: 'sync' })

const { data, isPending: loading, error, refetch } = useTasks(() => ({
  status: statuses[currentFilter.value],
  agent_id: agentFilter.value || undefined,
  source: sourceFilter.value || undefined,
  search: searchQuery.value.trim() || undefined,
  limit: perPage.value,
  cursor: cursor.value,
}))
const { data: counts } = useTaskCounts()
const { data: actors } = useWorkActors()
const taskCounts = computed(() => counts.value ?? { total: 0, pending: 0, active: 0, completed: 0 })
const agents = computed(() => actors.value?.filter(actor => actor.type === 'agent') ?? [])
const tasks = computed(() => data.value?.data ?? [])
const firstParent = computed(() => tasks.value.find(task => task.subtask_count > 0)?.id)
const nextCursor = computed(() => data.value?.meta.next_cursor)
const previousCursor = computed(() => data.value?.meta.prev_cursor)
const activeStatusLabel = computed(() => statusFilters.find(filter => filter.value === currentFilter.value)?.label)

function goToPage(position: string | null | undefined, direction: -1 | 1) {
  if (!position) return
  cursor.value = position
  pageNumber.value = Math.max(1, pageNumber.value + direction)
}
</script>
