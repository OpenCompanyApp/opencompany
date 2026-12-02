<template>
  <Modal :open="open" title="Create New Task" @update:open="$emit('update:open', $event)">
      <form class="space-y-5" @submit.prevent="createTask">
        <!-- Title -->
        <div>
          <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
            Title <span class="text-red-400">*</span>
          </label>
          <input
            v-model="form.title"
            type="text"
            class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-500 focus:border-neutral-300 focus:outline-none"
            placeholder="Enter task title..."
            required
          />
        </div>

        <!-- Description -->
        <div>
          <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
            Description
          </label>
          <textarea
            v-model="form.description"
            rows="3"
            class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 placeholder:text-neutral-500 resize-none focus:border-neutral-300 focus:outline-none"
            placeholder="Add a description..."
          />
        </div>

        <!-- Status & Priority -->
        <div class="grid grid-cols-2 gap-4">
          <div>
            <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
              Status
            </label>
            <select
              v-model="form.status"
              class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 focus:outline-none"
            >
              <option v-for="s in sortedStatuses" :key="s.slug" :value="s.slug">{{ s.name }}</option>
            </select>
          </div>
          <div>
            <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
              Priority
            </label>
            <select
              v-model="form.priority"
              class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 focus:outline-none"
            >
              <option value="low">Low</option>
              <option value="medium">Medium</option>
              <option value="high">High</option>
              <option value="urgent">Urgent</option>
            </select>
          </div>
        </div>

        <!-- Assignee -->
        <div>
          <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
            Assignee
          </label>
          <select
            v-model="form.assignee_id"
            class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 focus:outline-none"
          >
            <option value="">No assignee</option>
            <optgroup label="Agents">
              <option v-for="agent in agents" :key="agent.id" :value="agent.id">
                {{ agent.name }} ({{ agent.agentType }})
              </option>
            </optgroup>
            <optgroup label="Humans">
              <option v-for="human in humans" :key="human.id" :value="human.id">
                {{ human.name }}
              </option>
            </optgroup>
          </select>
        </div>

        <!-- Due Date -->
        <div>
          <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
            Due Date
          </label>
          <input
            v-model="form.due_date"
            type="date"
            class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 focus:outline-none"
          />
        </div>

        <!-- Channel -->
        <div>
          <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-300 mb-2">
            Channel
          </label>
          <select
            v-model="form.channel_id"
            class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 focus:outline-none"
          >
            <option value="">No channel</option>
            <option v-for="channel in channels" :key="channel.id" :value="channel.id">
              #{{ channel.name }}
            </option>
          </select>
        </div>
      </form>

    <template #footer>
      <div class="flex justify-end gap-3">
        <Button
          variant="outline"
          @click="$emit('update:open', false)"
        >
          Cancel
        </Button>
        <Button
          :disabled="creating || !form.title.trim()"
          :loading="creating"
          @click="createTask"
        >
          Create Task
        </Button>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import type { User } from '@/types'
import type { ListItemStatus, ListStatus, Priority, Schema } from '../types'
import Modal from '@/components/shared/Modal.vue'
import Button from '@/components/shared/Button.vue'

interface Channel {
  id: string
  name: string
}

const props = defineProps<{
  open: boolean
  creating?: boolean
  initialStatus?: ListItemStatus
  statuses?: ListStatus[]
  parentId?: string | null
  users?: User[]
  channels?: Channel[]
}>()

const emit = defineEmits<{
  'update:open': [value: boolean]
  'created': [data: Schema['ListItemCreate']]
}>()

const agents = computed(() => (props.users ?? []).filter((u: User) => u.type === 'agent'))
const humans = computed(() => (props.users ?? []).filter((u: User) => u.type === 'human'))
const channels = computed<Channel[]>(() => props.channels ?? [])
const sortedStatuses = computed(() =>
  [...(props.statuses ?? [])].sort((a, b) => a.position - b.position)
)
const defaultStatusSlug = computed(() =>
  sortedStatuses.value.find(s => s.is_default)?.slug ?? sortedStatuses.value.find(s => !s.is_done)?.slug ?? 'backlog'
)

const form = ref({
  title: '',
  description: '',
  status: (props.initialStatus || defaultStatusSlug.value) as ListItemStatus,
  priority: 'medium' as Priority,
  assignee_id: '',
  due_date: '',
  channel_id: '',
})

// Reset form when modal opens
watch(() => props.open, (open) => {
  if (open) {
    form.value = {
      title: '',
      description: '',
      status: props.initialStatus || defaultStatusSlug.value,
      priority: 'medium',
      assignee_id: '',
      due_date: '',
      channel_id: '',
    }
  }
})

function createTask() {
  if (props.creating || !form.value.title.trim()) return

  emit('created', {
    title: form.value.title.trim(),
    description: form.value.description.trim() || undefined,
    status: form.value.status,
    priority: form.value.priority,
    assignee_id: form.value.assignee_id || null,
    due_date: form.value.due_date || null,
    channel_id: form.value.channel_id || null,
    parent_id: props.parentId || null,
  })
}
</script>
