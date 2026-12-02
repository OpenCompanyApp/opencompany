<template>
  <div class="flex flex-col gap-4 min-h-[500px] sm:flex-row">
    <!-- File List (Left Panel) -->
    <div class="flex gap-1 overflow-x-auto sm:block sm:w-56 sm:shrink-0 sm:space-y-1">
      <button
        v-for="file in orderedFiles"
        :key="file.kind"
        type="button"
        :class="[
          'min-w-24 sm:w-full flex items-start gap-3 px-3 py-2.5 rounded-lg text-left transition-colors',
          activeFile === file.kind
            ? 'bg-neutral-100 dark:bg-neutral-800'
            : 'hover:bg-neutral-50 dark:hover:bg-neutral-800/50'
        ]"
        @click="selectFile(file.kind)"
      >
        <Icon
          :name="FILE_META[file.kind]?.icon ?? 'ph:file-md'"
          :class="[
            'w-4 h-4 mt-0.5 shrink-0',
            activeFile === file.kind
              ? 'text-neutral-900 dark:text-white'
              : 'text-neutral-400 dark:text-neutral-500'
          ]"
        />
        <div class="min-w-0">
          <div :class="[
            'text-sm font-medium truncate',
            activeFile === file.kind
              ? 'text-neutral-900 dark:text-white'
              : 'text-neutral-700 dark:text-neutral-300'
          ]">
            {{ FILE_META[file.kind]?.label ?? file.kind }}
          </div>
          <div class="text-xs text-neutral-400 dark:text-neutral-500 truncate">
            {{ FILE_META[file.kind]?.description ?? file.title }}
          </div>
          <div v-if="drafts[file.kind] !== undefined && drafts[file.kind] !== getBaseContent(file.kind)" class="flex items-center gap-1 mt-0.5">
            <span class="w-1.5 h-1.5 rounded-full bg-amber-500" />
            <span class="text-xs text-amber-500">Unsaved</span>
          </div>
        </div>
      </button>
    </div>

    <!-- Editor (Right Panel) -->
    <div class="flex-1 min-w-0">
      <template v-if="activeFile && activeEntry">
        <!-- Editor Header -->
        <div class="flex items-center justify-between mb-3">
          <div>
            <h3 class="text-sm font-medium text-neutral-900 dark:text-white">
              {{ FILE_META[activeFile]?.label ?? activeFile }}.md
            </h3>
            <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-0.5">
              {{ FILE_META[activeFile]?.description }}
              <span v-if="activeEntry.updated_at"> · Updated {{ formatDate(activeEntry.updated_at) }}</span>
            </p>
          </div>
          <div class="flex items-center gap-2">
            <span v-if="isDirty" class="text-xs text-amber-500">Unsaved changes</span>
            <button
              v-if="isDirty"
              type="button"
              class="px-3 py-1.5 text-xs font-medium rounded-md text-neutral-600 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-neutral-100 dark:hover:bg-neutral-800 transition-colors"
              @click="resetDraft"
            >
              Reset
            </button>
            <button
              v-if="isDirty"
              type="button"
              class="px-3 py-1.5 text-xs font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
              :disabled="saving"
              @click="save"
            >
              {{ saving ? 'Saving...' : 'Save' }}
            </button>
          </div>
        </div>

        <!-- Editor Card -->
        <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 overflow-hidden">
          <!-- Edit/Preview Tabs -->
          <div class="flex border-b border-neutral-200 dark:border-neutral-700">
            <button
              type="button"
              :class="[
                'px-4 py-2 text-sm font-medium transition-colors',
                !showPreview
                  ? 'text-neutral-900 dark:text-white border-b-2 border-neutral-900 dark:border-white'
                  : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'
              ]"
              @click="showPreview = false"
            >
              Edit
            </button>
            <button
              type="button"
              :class="[
                'px-4 py-2 text-sm font-medium transition-colors',
                showPreview
                  ? 'text-neutral-900 dark:text-white border-b-2 border-neutral-900 dark:border-white'
                  : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'
              ]"
              @click="showPreview = true"
            >
              Preview
            </button>
          </div>

          <!-- Content -->
          <div class="p-4">
            <textarea
              v-if="!showPreview"
              v-model="currentDraft"
              :readonly="!editable"
              aria-label="Prompt file content"
              rows="20"
              class="w-full bg-transparent text-sm text-neutral-900 dark:text-white font-mono focus:outline-none resize-none"
              :placeholder="FILE_META[activeFile]?.placeholder ?? 'Enter content...'"
            />
            <div
              v-else
              class="prose prose-neutral dark:prose-invert prose-sm max-w-none min-h-[30rem]"
              v-html="renderedContent"
            />
          </div>
        </div>
      </template>

      <!-- No File Selected -->
      <div v-else class="flex items-center justify-center h-full text-neutral-400 dark:text-neutral-500">
        <div class="text-center">
          <Icon name="ph:file-md" class="w-10 h-10 mx-auto mb-2 opacity-50" />
          <p class="text-sm">Select a file to edit</p>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { marked } from 'marked'
import Icon from '@/components/shared/Icon.vue'

import { sanitizeHtml } from '@/utils/sanitize'
import type { IdentityFile } from './queries'

const props = defineProps<{
  files: IdentityFile[]
  saving?: boolean
  editable: boolean
}>()

const emit = defineEmits<{
  save: [fileType: IdentityFile['kind'], content: string]
}>()

const FILE_META: Record<string, { label: string; description: string; icon: string; placeholder?: string }> = {
  identity: {
    label: 'Identity',
    description: 'Personality, tone, values, and communication style',
    icon: 'ph:identification-card',
    placeholder: '# Identity\n\n- **Name**: ...\n- **Type**: ...\n- **Emoji**: ...\n\n## Personality\n\nHelpful, focused, and efficient.\n\n## Core Values\n\n- Be helpful and accurate\n- Communicate clearly\n\n## Communication Style\n\n- Use clear, professional language',
  },
  instructions: {
    label: 'Instructions',
    description: 'Operating manual, tools, user context, domain knowledge',
    icon: 'ph:book-open-text',
    placeholder: '# Operating Instructions\n\n## User Context\n\n## Agent Network\n\n## Tool Guidelines\n',
  },
  memory: {
    label: 'Memory',
    description: 'Core knowledge (always in prompt) + index to topic/peer files',
    icon: 'ph:brain',
    placeholder: '# Memory\n\n## Core Knowledge\n\n(Important persistent facts)\n\n## People\n\n(References to peer memory files)\n\n## Topics\n\n(References to knowledge files)',
  },
}

const FILE_ORDER: IdentityFile['kind'][] = ['identity', 'instructions', 'memory']

const activeFile = ref<IdentityFile['kind'] | null>(null)
const showPreview = ref(false)
const drafts = ref<Record<string, string>>({})

// Keep unsaved edits when a realtime snapshot arrives. Refresh clean drafts.
const base = new Map<string, string>()
watch(() => props.files, (files) => {
  for (const file of files) {
    if (drafts.value[file.kind] === undefined || drafts.value[file.kind] === base.get(file.kind)) {
      drafts.value[file.kind] = file.content
    }
    base.set(file.kind, file.content)
  }
  // Auto-select first file if nothing selected
  if (!activeFile.value && files.length > 0) {
    const firstOrdered = FILE_ORDER.find(type => files.some(f => f.kind === type))
    activeFile.value = firstOrdered ?? files[0].kind
  }
}, { immediate: true })

const orderedFiles = computed(() => {
  return FILE_ORDER
    .map(type => props.files.find(f => f.kind === type))
    .filter((f): f is IdentityFile => !!f)
})

const activeEntry = computed(() => {
  if (!activeFile.value) return null
  return props.files.find(f => f.kind === activeFile.value) ?? null
})

const getBaseContent = (type: string) => {
  return props.files.find(f => f.kind === type)?.content ?? ''
}

const currentDraft = computed({
  get: () => {
    if (!activeFile.value) return ''
    return drafts.value[activeFile.value] ?? getBaseContent(activeFile.value)
  },
  set: (value: string) => {
    if (!activeFile.value) return
    drafts.value[activeFile.value] = value
  },
})

const isDirty = computed(() => {
  if (!activeFile.value) return false
  return currentDraft.value !== getBaseContent(activeFile.value)
})

const renderedContent = computed(() => {
  if (!currentDraft.value) {
    return '<p class="text-neutral-400">No content</p>'
  }
  return sanitizeHtml(marked.parse(currentDraft.value, { async: false }))
})

const selectFile = (type: IdentityFile['kind']) => {
  activeFile.value = type
  showPreview.value = false
}

const resetDraft = () => {
  if (!activeFile.value) return
  drafts.value[activeFile.value] = getBaseContent(activeFile.value)
}

const save = () => {
  if (!props.editable || !activeFile.value || !isDirty.value) return
  emit('save', activeFile.value, currentDraft.value)
}

const formatDate = (dateStr: string): string => {
  const d = new Date(dateStr)
  if (isNaN(d.getTime())) return ''
  return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' })
}
</script>
