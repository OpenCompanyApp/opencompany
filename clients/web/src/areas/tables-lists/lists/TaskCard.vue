<template>
  <div
    :class="[
      'relative group overflow-hidden transition-all duration-150',
      sizeConfig[size].container,
      variantClasses[variant],
      selected && 'ring-2 ring-neutral-900 dark:ring-white ring-offset-2 ring-offset-white dark:ring-offset-neutral-900',
      !!task.completed_at && 'opacity-75',
      dragging && 'opacity-50',
      !disabled && 'cursor-grab active:cursor-grabbing',
      disabled && 'opacity-50 cursor-not-allowed'
    ]"
    :draggable="!disabled"
    @dragstart="handleDragStart"
    @dragend="handleDragEnd"
    @click="!disabled && $emit('click')"
    @dblclick="!disabled && $emit('open')"
  >
    <!-- Selection checkbox -->
    <Transition
      enter-active-class="transition-all duration-150 ease-out"
      leave-active-class="transition-all duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <div
        v-if="selectable"
        :class="[
          'absolute z-10 opacity-0 group-hover:opacity-100 transition-opacity',
          sizeConfig[size].checkbox
        ]"
      >
        <button
          :class="[
            'flex items-center justify-center rounded-md border-2 transition-all duration-150',
            selected
              ? 'bg-neutral-900 dark:bg-white border-neutral-900 dark:border-white'
              : 'bg-white dark:bg-neutral-800 border-neutral-300 dark:border-neutral-600 hover:border-neutral-900 dark:hover:border-white'
          ]"
          @click.stop="$emit('select')"
        >
          <Icon
            v-if="selected"
            name="ph:check-bold"
            :class="['text-white', sizeConfig[size].checkIcon]"
          />
        </button>
      </div>
    </Transition>

    <!-- Priority indicator bar -->
    <div
      :class="[
        'absolute top-0 left-0 right-0 h-1 transition-all duration-150',
        priorityColorMap[task.priority]
      ]"
    />

    <!-- Header -->
    <div :class="['flex items-start justify-between', sizeConfig[size].header]">
      <!-- Priority badge -->
      <div class="flex items-center gap-2">
        <span
          :class="[
            'font-semibold rounded-lg flex items-center gap-1',
            sizeConfig[size].priorityBadge,
            priorityClasses[task.priority]
          ]"
        >
          <span
            :class="[
              'w-1.5 h-1.5 rounded-full',
              priorityDotClasses[task.priority]
            ]"
          />
          {{ priorityLabels[task.priority] }}
        </span>

      </div>

    </div>

    <!-- ID badge -->
    <span
      v-if="showId && task.id"
      :class="[
        'text-neutral-400 dark:text-neutral-500 font-mono bg-neutral-100 dark:bg-neutral-700 rounded',
        sizeConfig[size].idBadge
      ]"
    >
      #{{ task.id.slice(0, 6) }}
    </span>

    <!-- Title -->
    <h4
      :class="[
        'font-medium leading-snug text-neutral-900 dark:text-white',
        sizeConfig[size].title,
        !!task.completed_at && 'line-through text-neutral-500 dark:text-neutral-400'
      ]"
    >
      {{ task.title }}
    </h4>

    <!-- Description -->
    <p
      v-if="task.description"
      :class="[
        'text-neutral-500 dark:text-neutral-400 line-clamp-2',
        sizeConfig[size].description
      ]"
    >
      {{ task.description }}
    </p>

    <!-- Footer -->
    <div :class="['flex items-center justify-between', sizeConfig[size].footer]">
      <!-- Assignees -->
      <div class="flex items-center">
        <div :class="['flex', sizeConfig[size].avatarStack]">
          <a v-if="task.assignee" :href="memberUrl(task.assignee)" @click.stop>
            <AgentAvatar
              :user="task.assignee"
              :size="avatarSize"
              class="ring-2 ring-white dark:ring-neutral-800 hover:ring-neutral-400 dark:hover:ring-neutral-500 transition-all"
            />
          </a>
          <a
            v-for="collab in (task.collaborators || []).slice(0, maxCollaborators)"
            :key="collab.id"
            :href="memberUrl(collab)"
            @click.stop
          >
            <AgentAvatar
              :user="collab"
              :size="avatarSize"
              class="ring-2 ring-white dark:ring-neutral-800 hover:ring-neutral-400 dark:hover:ring-neutral-500 transition-all"
            />
          </a>
        </div>
        <span
          v-if="task.collaborators && task.collaborators.length > maxCollaborators"
          :class="['text-neutral-500 dark:text-neutral-400 ml-1', sizeConfig[size].moreCount]"
        >
          +{{ task.collaborators.length - maxCollaborators }}
        </span>
      </div>

      <!-- Meta info -->
      <div :class="['flex items-center', sizeConfig[size].metaGap]">
        <!-- Due date -->
        <div
          v-if="task.due_date"
          :class="[
            'flex items-center rounded-md px-1.5 py-0.5 -mx-1.5 transition-colors duration-150',
            'hover:bg-neutral-50 dark:hover:bg-neutral-700 cursor-default',
            sizeConfig[size].metaItem,
            isOverdue ? 'text-red-600 hover:bg-red-50 dark:hover:bg-red-900/30' : isPastDue ? 'text-amber-600 hover:bg-amber-50 dark:hover:bg-amber-900/30' : 'text-neutral-500 dark:text-neutral-400'
          ]"
        >
          <Icon name="ph:calendar" :class="['mr-1', sizeConfig[size].metaIcon]" />
          <span>{{ formatDueDate(task.due_date) }}</span>
        </div>

      </div>
    </div>

    <!-- Completion indicator -->
    <Transition
      enter-active-class="transition-all duration-150 ease-out"
      leave-active-class="transition-all duration-100 ease-out"
      enter-from-class="opacity-0"
      leave-to-class="opacity-0"
    >
      <div
        v-if="!!task.completed_at && task.completed_at"
        :class="[
          'flex items-center border-t border-neutral-200 dark:border-neutral-700',
          sizeConfig[size].completionBar
        ]"
      >
        <Icon name="ph:check-circle-fill" :class="['text-green-600 dark:text-green-500 mr-2', sizeConfig[size].completionIcon]" />
        <span :class="['text-neutral-500 dark:text-neutral-400', sizeConfig[size].completionText]">
          Completed {{ formatDate(task.completed_at) }}
        </span>
      </div>
    </Transition>

  </div>
</template>

<script setup lang="ts">
import { ref, computed } from 'vue'
import { useMemberHref } from '../useMemberHref'
import type { ListItem, Priority } from '../types'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import Tooltip from '@/components/shared/Tooltip.vue'

const memberUrl = useMemberHref()

// Types
type CardSize = 'sm' | 'md' | 'lg'
type CardVariant = 'default' | 'outlined' | 'elevated'

interface SizeConfig {
  container: string
  checkbox: string
  checkIcon: string
  header: string
  priorityBadge: string
  idBadge: string
  title: string
  description: string
  footer: string
  avatarStack: string
  moreCount: string
  metaGap: string
  metaItem: string
  metaIcon: string
  completionBar: string
  completionIcon: string
  completionText: string
}

// Props
const props = withDefaults(defineProps<{
  task: ListItem
  size?: CardSize
  variant?: CardVariant
  selectable?: boolean
  selected?: boolean
  disabled?: boolean
  showId?: boolean
  maxLabels?: number
  maxCollaborators?: number
}>(), {
  size: 'md',
  variant: 'default',
  selectable: false,
  selected: false,
  disabled: false,
  showId: false,
  maxCollaborators: 2,
})

// Emits
const emit = defineEmits<{
  click: []
  open: []
  select: []
  dragStart: [task: ListItem]
  dragEnd: []
}>()

// Size configuration
const sizeConfig: Record<CardSize, SizeConfig> = {
  sm: {
    container: 'bg-white dark:bg-neutral-800 rounded-lg p-3 border border-neutral-200 dark:border-neutral-700',
    checkbox: 'top-2 left-2 w-4 h-4',
    checkIcon: 'w-2.5 h-2.5',
    header: 'gap-2 mb-2',
    priorityBadge: 'px-1.5 py-0.5 text-[10px]',
    idBadge: 'text-[9px] px-1 py-0.5 mb-1 inline-block',
    title: 'text-xs mb-1.5',
    description: 'text-[10px] mb-2',
    footer: 'mt-2 pt-2 border-t border-neutral-100 dark:border-neutral-700',
    avatarStack: '-space-x-1.5',
    moreCount: 'text-[10px]',
    metaGap: 'gap-2',
    metaItem: 'text-[10px]',
    metaIcon: 'w-3 h-3',
    completionBar: 'mt-2 pt-2 text-[10px]',
    completionIcon: 'w-3 h-3',
    completionText: 'text-[10px]',
  },
  md: {
    container: 'bg-white dark:bg-neutral-800 rounded-lg p-4 border border-neutral-200 dark:border-neutral-700',
    checkbox: 'top-3 left-3 w-5 h-5',
    checkIcon: 'w-3 h-3',
    header: 'gap-2 mb-3',
    priorityBadge: 'px-2 py-0.5 text-xs',
    idBadge: 'text-[10px] px-1.5 py-0.5 mb-1.5 inline-block',
    title: 'text-sm mb-2',
    description: 'text-xs mb-3',
    footer: 'mt-3 pt-3 border-t border-neutral-100 dark:border-neutral-700',
    avatarStack: '-space-x-2',
    moreCount: 'text-xs',
    metaGap: 'gap-3',
    metaItem: 'text-xs',
    metaIcon: 'w-3.5 h-3.5',
    completionBar: 'mt-3 pt-3 text-xs',
    completionIcon: 'w-4 h-4',
    completionText: 'text-xs',
  },
  lg: {
    container: 'bg-white dark:bg-neutral-800 rounded-lg p-5 border border-neutral-200 dark:border-neutral-700',
    checkbox: 'top-4 left-4 w-6 h-6',
    checkIcon: 'w-4 h-4',
    header: 'gap-3 mb-4',
    priorityBadge: 'px-2.5 py-1 text-sm',
    idBadge: 'text-xs px-2 py-1 mb-2 inline-block',
    title: 'text-base mb-2.5',
    description: 'text-sm mb-4',
    footer: 'mt-4 pt-4 border-t border-neutral-100 dark:border-neutral-700',
    avatarStack: '-space-x-2.5',
    moreCount: 'text-sm',
    metaGap: 'gap-4',
    metaItem: 'text-sm',
    metaIcon: 'w-4 h-4',
    completionBar: 'mt-4 pt-4 text-sm',
    completionIcon: 'w-5 h-5',
    completionText: 'text-sm',
  },
}

// Variant classes
const variantClasses: Record<CardVariant, string> = {
  default: 'hover:border-neutral-300 dark:hover:border-neutral-600 hover:shadow-sm',
  outlined: 'border-2 hover:border-neutral-400 dark:hover:border-neutral-500 hover:shadow-sm',
  elevated: 'shadow-sm hover:shadow-md',
}

// Priority styling
const priorityClasses: Record<Priority, string> = {
  low: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
  medium: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
  high: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
  urgent: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
}

const priorityColorMap: Record<Priority, string> = {
  low: 'bg-neutral-300',
  medium: 'bg-neutral-400',
  high: 'bg-neutral-500',
  urgent: 'bg-neutral-600',
}

const priorityDotClasses: Record<Priority, string> = {
  low: 'bg-neutral-400',
  medium: 'bg-neutral-500',
  high: 'bg-neutral-600',
  urgent: 'bg-neutral-700',
}

const priorityLabels: Record<Priority, string> = {
  low: 'Low',
  medium: 'Medium',
  high: 'High',
  urgent: 'Urgent',
}

// Type icons
const avatarSize = computed(() => {
  return props.size === 'sm' ? 'xs' : props.size === 'lg' ? 'md' : 'sm'
})

const isOverdue = computed(() => {
  if (!props.task.due_date) return false
  return new Date(props.task.due_date) < new Date()
})

const isPastDue = computed(() => {
  if (!props.task.due_date) return false
  const due_date = new Date(props.task.due_date)
  const now = new Date()
  const diffTime = due_date.getTime() - now.getTime()
  const diffDays = diffTime / (1000 * 60 * 60 * 24)
  return diffDays <= 1 && diffDays > 0
})

// State
const dragging = ref(false)

// Methods
const formatDate = (date: string) => {
  const d = new Date(date)
  return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
}

const formatDueDate = (date: Date | string) => {
  const d = new Date(date)
  const now = new Date()
  const diffTime = d.getTime() - now.getTime()
  const diffDays = Math.ceil(diffTime / (1000 * 60 * 60 * 24))

  if (diffDays < 0) return `${Math.abs(diffDays)}d overdue`
  if (diffDays === 0) return 'Today'
  if (diffDays === 1) return 'Tomorrow'
  if (diffDays < 7) return `${diffDays}d`
  return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
}

const handleDragStart = (event: DragEvent) => {
  if (props.disabled) return
  dragging.value = true
  if (event.dataTransfer) {
    event.dataTransfer.setData('taskId', props.task.id)
    event.dataTransfer.effectAllowed = 'move'
  }
}

const handleDragEnd = () => {
  dragging.value = false
}
</script>

<!-- No custom styles needed -->
