<template>
  <div class="min-h-[28px] flex items-center" @focusin="startEditing" @input="keepDraft" @focusout="stopEditing">
    <!-- Text -->
    <input
      v-if="column.type === 'text'"
      type="text"
      :value="draft ?? String(value || '')"
      class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:ring-0 focus:outline-none"
      placeholder="Enter text..."
      @blur="handleUpdate($event.target as HTMLInputElement)"
      @keydown.enter="($event.target as HTMLInputElement).blur()"
    >

    <!-- Number -->
    <input
      v-else-if="column.type === 'number'"
      type="number"
      :value="draft ?? value ?? ''"
      class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:ring-0 focus:outline-none"
      placeholder="0"
      @blur="handleNumberUpdate($event.target as HTMLInputElement)"
      @keydown.enter="($event.target as HTMLInputElement).blur()"
    >

    <!-- Date -->
    <input
      v-else-if="column.type === 'date'"
      type="date"
      :value="draft ?? formatDate(value)"
      class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white focus:ring-0 focus:outline-none cursor-pointer"
      @change="handleDateUpdate($event.target as HTMLInputElement)"
    >

    <!-- Checkbox -->
    <div v-else-if="column.type === 'checkbox'" class="flex items-center">
      <Checkbox
        :checked="Boolean(value)"
        @update:checked="save"
      />
    </div>

    <!-- Select -->
    <div v-else-if="column.type === 'select'" class="w-full">
      <select
        :value="draft ?? String(value || '')"
        class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white focus:ring-0 focus:outline-none cursor-pointer appearance-none pr-6"
        @change="save(($event.target as HTMLSelectElement).value)"
      >
        <option value="" class="dark:bg-neutral-800">Select...</option>
        <option
          v-for="option in (column.options?.choices as string[]) || []"
          :key="option"
          :value="option"
          class="dark:bg-neutral-800"
        >
          {{ option }}
        </option>
      </select>
    </div>

    <!-- Multi-select -->
    <div v-else-if="column.type === 'multiselect'" class="flex flex-wrap items-center gap-1 w-full">
      <Badge
        v-for="item in selectedMultiselectItems"
        :key="item"
        :label="item"
        size="xs"
        variant="default"
        style="soft"
        removable
        @remove="handleRemoveMultiselectItem(item)"
      />
      <DropdownMenu
        v-if="availableMultiselectOptions.length > 0"
        :items="multiselectMenuItems"
        side="bottom"
        align="start"
      >
        <button
          type="button"
          class="inline-flex items-center gap-0.5 px-1.5 py-0.5 text-xs text-neutral-500 hover:text-neutral-700 dark:hover:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-700 rounded transition-colors"
        >
          <Icon name="ph:plus" class="w-3 h-3" />
          <span>Add</span>
        </button>
      </DropdownMenu>
      <span
        v-else-if="selectedMultiselectItems.length === 0"
        class="text-sm text-neutral-400"
      >
        Select...
      </span>
    </div>

    <!-- URL -->
    <div v-else-if="column.type === 'url'" class="flex items-center gap-2 w-full group/url">
      <template v-if="!isEditingUrl">
        <a
          v-if="webUrl"
          :href="webUrl"
          target="_blank"
          rel="noopener noreferrer"
          class="text-sm text-blue-500 hover:underline truncate flex-1"
          @click.stop
        >
          {{ formatUrl(String(value)) }}
        </a>
        <span v-else class="text-sm text-neutral-400 flex-1 truncate">{{ value || '-' }}</span>
        <button
          type="button"
          class="p-0.5 opacity-100 md:opacity-0 md:group-hover/url:opacity-100 md:focus:opacity-100 rounded hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-all shrink-0"
          @click="startEditingUrl"
        >
          <Icon name="ph:pencil" class="w-3.5 h-3.5 text-neutral-400" />
        </button>
      </template>
      <input
        v-else
        ref="urlInputRef"
        type="url"
        :value="draft ?? String(value || '')"
        placeholder="Enter URL..."
        class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:ring-0 focus:outline-none"
        @blur="handleUrlUpdate"
        @keydown.enter="($event.target as HTMLInputElement).blur()"
        @keydown.escape="isEditingUrl = false; stopEditing()"
      >
    </div>

    <!-- Email -->
    <div v-else-if="column.type === 'email'" class="flex items-center gap-2 w-full group/email">
      <template v-if="!isEditingEmail">
        <a
          v-if="value"
          :href="`mailto:${String(value)}`"
          class="text-sm text-blue-500 hover:underline truncate flex-1"
          @click.stop
        >
          {{ value }}
        </a>
        <span v-else class="text-sm text-neutral-400 flex-1">-</span>
        <button
          type="button"
          class="p-0.5 opacity-100 md:opacity-0 md:group-hover/email:opacity-100 md:focus:opacity-100 rounded hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-all shrink-0"
          @click="startEditingEmail"
        >
          <Icon name="ph:pencil" class="w-3.5 h-3.5 text-neutral-400" />
        </button>
      </template>
      <input
        v-else
        ref="emailInputRef"
        type="email"
        :value="draft ?? String(value || '')"
        placeholder="Enter email..."
        class="w-full bg-transparent border-0 p-0 text-sm text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:ring-0 focus:outline-none"
        @blur="handleEmailUpdate"
        @keydown.enter="($event.target as HTMLInputElement).blur()"
        @keydown.escape="isEditingEmail = false; stopEditing()"
      >
    </div>

    <!-- Default text display -->
    <span v-else class="text-sm text-neutral-900 dark:text-white">
      {{ value ?? '-' }}
    </span>
  </div>
</template>

<script setup lang="ts">
import { ref, shallowRef, computed, nextTick } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import Checkbox from '@/components/shared/Checkbox.vue'
import Badge from '@/components/shared/Badge.vue'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import type { DataTableColumn, DataTableRow } from '../types'
import type { CellEdit } from './useCellEdits'

const props = defineProps<{
  column: DataTableColumn
  row: DataTableRow
}>()

const emit = defineEmits<{
  update: [edit: CellEdit]
}>()

// While a field has focus, a newer row does not replace the text in it. The
// edit is based on the row that the person saw when they started.
const editing = shallowRef<DataTableRow>()
const draft = ref<string>()
const value = computed(() => (editing.value ?? props.row).data?.[props.column.id])

function startEditing(event: FocusEvent) {
  if ((event.target as HTMLElement).matches('input, select')) editing.value = props.row
}

function keepDraft(event: Event) {
  if (editing.value) draft.value = (event.target as HTMLInputElement).value
}

function stopEditing() {
  editing.value = undefined
  draft.value = undefined
}

function save(next: unknown) {
  emit('update', { row: editing.value ?? props.row, column: props.column.id, value: next })
}

// Edit states
const webUrl = computed(() => {
  if (typeof value.value !== 'string') return undefined
  try {
    const url = new URL(value.value)
    return url.protocol === 'https:' || url.protocol === 'http:' ? url.href : undefined
  } catch {
    return undefined
  }
})
const isEditingUrl = ref(false)
const isEditingEmail = ref(false)
const urlInputRef = ref<HTMLInputElement | null>(null)
const emailInputRef = ref<HTMLInputElement | null>(null)

// Multiselect computed
const selectedMultiselectItems = computed(() => {
  if (!Array.isArray(value.value)) return []
  return value.value as string[]
})

const availableMultiselectOptions = computed(() => {
  const choices = (props.column.options?.choices as string[]) || []
  return choices.filter(c => !selectedMultiselectItems.value.includes(c))
})

const multiselectMenuItems = computed(() => {
  return availableMultiselectOptions.value.map(option => ({
    label: option,
    click: () => handleAddMultiselectItem(option),
  }))
})

// Handlers
const handleUpdate = (input: HTMLInputElement) => {
  if (input.value !== String(value.value || '')) {
    save(input.value)
  }
}

const handleNumberUpdate = (input: HTMLInputElement) => {
  if (input.value === String(value.value ?? '')) return
  const num = parseFloat(input.value)
  if (!isNaN(num) && num !== value.value) {
    save(num)
  } else if (input.value === '' && value.value !== 0) {
    save(0)
  }
}

const handleDateUpdate = (input: HTMLInputElement) => {
  save(input.value)
}

// Multiselect handlers
const handleAddMultiselectItem = (item: string) => {
  const current = Array.isArray(value.value) ? [...value.value] : []
  current.push(item)
  save(current)
}

const handleRemoveMultiselectItem = (item: string) => {
  const current = Array.isArray(value.value) ? value.value.filter(v => v !== item) : []
  save(current)
}

// URL handlers
const startEditingUrl = () => {
  isEditingUrl.value = true
  nextTick(() => urlInputRef.value?.focus())
}

const handleUrlUpdate = (event: FocusEvent) => {
  const input = event.target as HTMLInputElement
  if (input.value !== String(value.value || '')) {
    save(input.value)
  }
  isEditingUrl.value = false
}

// Email handlers
const startEditingEmail = () => {
  isEditingEmail.value = true
  nextTick(() => emailInputRef.value?.focus())
}

const handleEmailUpdate = (event: FocusEvent) => {
  const input = event.target as HTMLInputElement
  if (input.value !== String(value.value || '')) {
    save(input.value)
  }
  isEditingEmail.value = false
}

// Formatters
const formatDate = (value: unknown): string => {
  if (!value) return ''
  try {
    const date = new Date(String(value))
    return date.toISOString().split('T')[0]
  } catch {
    return ''
  }
}

const formatUrl = (url: string): string => {
  try {
    const parsed = new URL(url)
    return parsed.hostname + (parsed.pathname !== '/' ? parsed.pathname : '')
  } catch {
    return url
  }
}
</script>
