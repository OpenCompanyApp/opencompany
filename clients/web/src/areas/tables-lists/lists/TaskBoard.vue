<template>
  <div
    :class="[
      'relative',
      sizeConfig[size].container,
      loading && 'pointer-events-none'
    ]"
  >
    <!-- Header -->
    <div
      v-if="showHeader"
      :class="[
        'flex items-center justify-between border-b border-neutral-200 dark:border-neutral-700',
        sizeConfig[size].header
      ]"
    >
      <div class="flex items-center gap-3">
        <h2 :class="['font-semibold text-neutral-900 dark:text-white', sizeConfig[size].title]">
          {{ title }}
        </h2>
        <span
          v-if="totalTasks > 0"
          :class="[
            'font-medium bg-neutral-100 dark:bg-neutral-800 text-neutral-500 dark:text-neutral-300 rounded-full',
            sizeConfig[size].badge
          ]"
        >
          {{ totalTasks }} {{ totalTasks === 1 ? 'task' : 'tasks' }}
        </span>
      </div>

      <!-- Quick stats -->
      <div :class="['flex items-center', sizeConfig[size].statsGap]">
        <div
          v-for="stat in columnStats"
          :key="stat.status"
          :class="['flex items-center', sizeConfig[size].stat]"
        >
          <span :class="['w-2 h-2 rounded-full mr-1.5', stat.color]" />
          <span class="text-neutral-500 dark:text-neutral-300">{{ stat.count }}</span>
        </div>
      </div>
    </div>

    <!-- Board content -->
    <div
      ref="boardRef"
      :class="[
        'flex overflow-x-auto',
        sizeConfig[size].board,
        scrollSnap && 'snap-x snap-mandatory'
      ]"
      @scroll="handleScroll"
    >
      <!-- Scroll shadow left -->
      <Transition
        enter-active-class="transition-opacity duration-200"
        leave-active-class="transition-opacity duration-150"
        enter-from-class="opacity-0"
        leave-to-class="opacity-0"
      >
        <div
          v-if="showLeftShadow"
          class="absolute left-0 top-0 bottom-0 w-8 bg-gradient-to-r from-white dark:from-neutral-900 to-transparent pointer-events-none z-10"
        />
      </Transition>

      <!-- Columns -->
      <TransitionGroup
        tag="div"
        :class="['flex', sizeConfig[size].columnsGap]"
        enter-active-class="transition-all duration-150 ease-out"
        leave-active-class="transition-all duration-100 ease-out"
        enter-from-class="opacity-0"
        leave-to-class="opacity-0"
        move-class="transition-transform duration-150 ease-out"
      >
        <TaskColumn
          v-for="column in visibleColumns"
          :key="column.status"
          :title="column.title"
          :icon="column.icon"
          :color="column.color"
          :tasks="tasksByStatus[column.status]"
          :status="column.status"
          :size="size"
          :collapsible="collapsibleColumns"
          :collapsed="collapsedColumns.includes(column.status)"
          :max-tasks="maxTasksPerColumn"
          :loading="loading"
          :class="[scrollSnap && 'snap-center']"
          @drop="handleDrop"
          @toggle="toggleColumnCollapse(column.status)"
          :can-create="props.canCreate"
          @add="$emit('addTask', column.status)"
          @task-click="(task) => $emit('taskClick', task)"
        />

      </TransitionGroup>

      <!-- Scroll shadow right -->
      <Transition
        enter-active-class="transition-opacity duration-200"
        leave-active-class="transition-opacity duration-150"
        enter-from-class="opacity-0"
        leave-to-class="opacity-0"
      >
        <div
          v-if="showRightShadow"
          class="absolute right-0 top-0 bottom-0 w-8 bg-gradient-to-l from-white dark:from-neutral-900 to-transparent pointer-events-none z-10"
        />
      </Transition>
    </div>

    <!-- Loading overlay -->
    <Transition
      enter-active-class="transition-opacity duration-200"
      leave-active-class="transition-opacity duration-150"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <div
        v-if="loading"
        class="absolute inset-0 bg-white/80 dark:bg-neutral-900/80 flex items-center justify-center z-20"
      >
        <div class="flex flex-col items-center gap-3">
          <div class="relative">
            <div class="w-10 h-10 border-3 border-neutral-200 dark:border-neutral-700 rounded-full" />
            <div class="absolute inset-0 w-10 h-10 border-3 border-neutral-600 dark:border-neutral-400 border-t-transparent rounded-full animate-spin" />
          </div>
          <span class="text-sm text-neutral-500 dark:text-neutral-300">Loading tasks...</span>
        </div>
      </div>
    </Transition>

    <!-- Empty state -->
    <Transition
      enter-active-class="transition-all duration-150 ease-out"
      leave-active-class="transition-all duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <div
        v-if="!loading && totalTasks === 0"
        :class="[
          'absolute inset-0 flex flex-col items-center justify-center text-center bg-white dark:bg-neutral-900 z-30',
          sizeConfig[size].emptyState
        ]"
      >
        <div
          :class="[
            'relative mb-4 rounded-lg bg-neutral-100 dark:bg-neutral-800 flex items-center justify-center',
            sizeConfig[size].emptyIcon
          ]"
        >
          <Icon
            name="ph:kanban"
            :class="['text-neutral-400 dark:text-neutral-400', sizeConfig[size].emptyIconSize]"
          />
        </div>
        <h3 :class="['font-semibold text-neutral-900 dark:text-white mb-1', sizeConfig[size].emptyTitle]">
          No tasks yet
        </h3>
        <p :class="['text-neutral-500 dark:text-neutral-300 max-w-sm', sizeConfig[size].emptyDescription]">
          Create your first task to get started with your project board
        </p>
        <button
          v-if="props.canCreate"
          :class="[
            'mt-4 flex items-center gap-2 bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg font-medium',
            'hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors',
            sizeConfig[size].emptyButton
          ]"
          @click="$emit('addTask', defaultStatus.value)"
        >
          <Icon name="ph:plus-bold" class="w-4 h-4" />
          <span>Create task</span>
        </button>
      </div>
    </Transition>

    <!-- Keyboard shortcuts hint -->
    <Transition
      enter-active-class="transition-all duration-150 ease-out"
      leave-active-class="transition-all duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <div
        v-if="showKeyboardHints && !loading && canCreate"
        :class="[
          'absolute flex items-center gap-4 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg shadow-sm',
          sizeConfig[size].keyboardHints
        ]"
      >
        <div class="flex items-center gap-1.5">
          <kbd
            :class="[
              'font-mono bg-neutral-50 dark:bg-neutral-700 border border-neutral-200 dark:border-neutral-600 rounded text-neutral-700 dark:text-neutral-200',
              sizeConfig[size].kbd
            ]"
          >
            N
          </kbd>
          <span class="text-neutral-500 dark:text-neutral-300">New task</span>
        </div>
      </div>
    </Transition>

    <!-- Drag preview placeholder -->
    <div
      v-if="draggedTask"
      class="fixed pointer-events-none z-50 opacity-80"
      :style="{ left: `${dragPosition.x}px`, top: `${dragPosition.y}px` }"
    >
      <TaskCard
        :task="draggedTask"
        :size="size"
        class="shadow-2xl rotate-3"
      />
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted, watch, nextTick } from 'vue'
import type { ListItem, ListItemStatus, ListStatus } from '../types'
import TaskColumn from './TaskColumn.vue'
import TaskCard from './TaskCard.vue'
import Icon from '@/components/shared/Icon.vue'

// Type alias for backwards compatibility

// Types
type BoardSize = 'sm' | 'md' | 'lg'

interface Column {
  status: ListItemStatus
  title: string
  icon: string
  color: string
}

interface ColumnStat {
  status: ListItemStatus
  count: number
  color: string
}

interface SizeConfig {
  container: string
  header: string
  title: string
  badge: string
  statsGap: string
  stat: string
  board: string
  columnsGap: string
  emptyState: string
  emptyIcon: string
  emptyIconSize: string
  emptyTitle: string
  emptyDescription: string
  emptyButton: string
  keyboardHints: string
  kbd: string
}

// Props
const props = withDefaults(defineProps<{
  tasks: ListItem[]
  statuses?: ListStatus[]
  title?: string
  showHeader?: boolean
  size?: BoardSize
  loading?: boolean
  collapsibleColumns?: boolean
  maxTasksPerColumn?: number
  scrollSnap?: boolean
  showKeyboardHints?: boolean
  canCreate?: boolean
}>(), {
  title: 'Task Board',
  showHeader: true,
  size: 'md',
  loading: false,
  collapsibleColumns: true,
  scrollSnap: false,
  showKeyboardHints: true,
  canCreate: true,
})

// Emits
const emit = defineEmits<{
  update: [taskId: string, newStatus: ListItemStatus, newIndex: number]
  addTask: [status: ListItemStatus]
  taskClick: [task: ListItem]
}>()

// Size configuration
const sizeConfig: Record<BoardSize, SizeConfig> = {
  sm: {
    container: 'min-h-[300px]',
    header: 'px-4 py-2 mb-3',
    title: 'text-sm',
    badge: 'text-[10px] px-1.5 py-0.5',
    statsGap: 'gap-3',
    stat: 'text-[10px]',
    board: 'gap-4 p-4 min-h-[250px]',
    columnsGap: 'gap-4',
    emptyState: 'p-4',
    emptyIcon: 'w-12 h-12',
    emptyIconSize: 'w-6 h-6',
    emptyTitle: 'text-sm',
    emptyDescription: 'text-xs',
    emptyButton: 'px-3 py-1.5 text-xs',
    keyboardHints: 'bottom-3 right-3 px-3 py-2 text-[10px]',
    kbd: 'px-1 py-0.5 text-[9px]',
  },
  md: {
    container: 'min-h-[400px]',
    header: 'px-6 py-3 mb-4',
    title: 'text-base',
    badge: 'text-xs px-2 py-0.5',
    statsGap: 'gap-4',
    stat: 'text-xs',
    board: 'gap-6 p-6 min-h-[350px]',
    columnsGap: 'gap-6',
    emptyState: 'p-6',
    emptyIcon: 'w-16 h-16',
    emptyIconSize: 'w-8 h-8',
    emptyTitle: 'text-base',
    emptyDescription: 'text-sm',
    emptyButton: 'px-4 py-2 text-sm',
    keyboardHints: 'bottom-4 right-4 px-4 py-2.5 text-xs',
    kbd: 'px-1.5 py-0.5 text-[10px]',
  },
  lg: {
    container: 'min-h-[500px]',
    header: 'px-8 py-4 mb-5',
    title: 'text-lg',
    badge: 'text-sm px-2.5 py-1',
    statsGap: 'gap-5',
    stat: 'text-sm',
    board: 'gap-8 p-8 min-h-[450px]',
    columnsGap: 'gap-8',
    emptyState: 'p-8',
    emptyIcon: 'w-20 h-20',
    emptyIconSize: 'w-10 h-10',
    emptyTitle: 'text-lg',
    emptyDescription: 'text-base',
    emptyButton: 'px-5 py-2.5 text-base',
    keyboardHints: 'bottom-5 right-5 px-5 py-3 text-sm',
    kbd: 'px-2 py-1 text-xs',
  },
}

// Color mapping for board column dots
const boardColorMap: Record<string, string> = {
  neutral: 'bg-neutral-400',
  blue: 'bg-blue-500',
  green: 'bg-green-500',
  yellow: 'bg-yellow-500',
  orange: 'bg-orange-500',
  red: 'bg-red-500',
  purple: 'bg-purple-500',
  pink: 'bg-pink-500',
}

// Dynamic columns from statuses prop
const columns = computed<Column[]>(() => {
  if (!props.statuses?.length) return []
  return [...props.statuses]
    .sort((a, b) => a.position - b.position)
    .map(s => ({
      status: s.slug,
      title: s.name,
      icon: s.icon,
      color: boardColorMap[s.color] ?? 'bg-neutral-400',
    }))
})

// State
const boardRef = ref<HTMLElement | null>(null)
const collapsedColumns = ref<ListItemStatus[]>([])
const showLeftShadow = ref(false)
const showRightShadow = ref(false)
const draggedTask = ref<ListItem | null>(null)
const dragPosition = ref({ x: 0, y: 0 })

// Computed
const visibleColumns = computed(() => columns.value)

const tasksByStatus = computed(() => {
  const grouped: Record<string, ListItem[]> = Object.create(null)
  for (const col of columns.value) {
    grouped[col.status] = []
  }

  props.tasks.forEach(task => {
    if (grouped[task.status]) {
      grouped[task.status].push(task)
    }
  })

  return grouped
})

const defaultStatus = computed(() => props.statuses?.find(status => status.is_default)?.slug
  ?? props.statuses?.find(status => !status.is_done)?.slug ?? 'backlog')
const totalTasks = computed(() => props.tasks.length)

const columnStats = computed<ColumnStat[]>(() => {
  return columns.value.map(column => ({
    status: column.status,
    count: tasksByStatus.value[column.status]?.length ?? 0,
    color: column.color,
  }))
})

// Methods
const handleDrop = (taskId: string, newStatus: ListItemStatus, newIndex: number) => {
  emit('update', taskId, newStatus, newIndex)
}

const toggleColumnCollapse = (status: ListItemStatus) => {
  const index = collapsedColumns.value.indexOf(status)
  if (index === -1) {
    collapsedColumns.value.push(status)
  } else {
    collapsedColumns.value.splice(index, 1)
  }
}

const handleScroll = () => {
  if (!boardRef.value) return

  const { scrollLeft, scrollWidth, clientWidth } = boardRef.value
  showLeftShadow.value = scrollLeft > 0
  showRightShadow.value = scrollLeft + clientWidth < scrollWidth - 10
}

// Keyboard shortcuts
const handleKeydown = (event: KeyboardEvent) => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented
    || (event.target instanceof HTMLElement && event.target.closest('input, textarea, select, [contenteditable], [role=dialog]'))) {
    return
  }

  switch (event.key.toLowerCase()) {
    case 'n':
      if (props.canCreate) {
        event.preventDefault()
        emit('addTask', defaultStatus.value)
      }
      break
  }
}

// Lifecycle
onMounted(() => {
  window.addEventListener('keydown', handleKeydown)
  // Check initial scroll state
  nextTick(() => {
    handleScroll()
  })
})

onUnmounted(() => {
  window.removeEventListener('keydown', handleKeydown)
})

// Watch for task changes to update scroll shadows
watch(() => props.tasks, () => {
  nextTick(() => {
    handleScroll()
  })
})
</script>

<style scoped>
.snap-x {
  scroll-snap-type: x mandatory;
}

.snap-center {
  scroll-snap-align: center;
}

.snap-mandatory {
  scroll-snap-type: x mandatory;
}
</style>
