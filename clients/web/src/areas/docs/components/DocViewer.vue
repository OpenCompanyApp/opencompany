<template>
  <div class="flex-1 bg-olympus-surface flex flex-col h-full overflow-hidden relative" :data-document-id="document?.id">
    <!-- Loading State -->
    <template v-if="loading">
      <DocViewerSkeleton />
    </template>

    <div v-else-if="error" class="flex-1 flex flex-col items-center justify-center" role="alert">
      <p class="text-sm text-red-600 dark:text-red-400">{{ missing ? 'Document not found.' : 'Could not load this document.' }}</p>
      <button v-if="!missing" class="mt-2 text-sm underline" @click="emit('retry')">Retry</button>
    </div>

    <!-- Content -->
    <template v-else-if="document">
      <!-- Header -->
      <DocViewerHeader
        :title="document.title"
        :author="document.author"
        :updated-at="document.updatedAt ?? undefined"
        :size="size"
        :is-locked="document.isSystem"
        :custom-color="document.color"
        :custom-icon="document.icon"
        :read-only="readOnly"
        :comments-count="commentCount"
        :show-comments="commentsOpen"
        :save-status="saveStatus"
        @history="emit('versionHistory')"
        @title-change="emit('update:title', $event)"
        @delete="emit('delete')"
        @toggle-comments="emit('toggleComments')"
        @update:color="(color) => emit('update:color', color)"
        @update:icon="(icon) => emit('update:icon', icon)"
        @reset-appearance="emit('resetAppearance')"
      />

      <!-- TipTap Editor (always mounted) -->
      <div class="flex-1 overflow-auto">
        <div class="max-w-3xl mx-auto px-8 py-6">
          <TipTapEditor
            :key="document.id"
            :content="document.content ?? ''"
            :content-format="document.contentFormat ?? 'markdown'"
            :editable="!readOnly && !document.isSystem"
            @update="emit('contentChange', $event)"
          />
        </div>
      </div>

      <footer v-if="!commentsOpen && commentCount > 0" class="flex justify-end border-t border-olympus-border px-8 py-2">
        <button
          type="button"
          class="flex items-center gap-1.5 px-2 py-1 rounded text-xs text-olympus-text-muted hover:text-olympus-text hover:bg-olympus-glass-hover transition-colors"
          @click="emit('openComments')"
        >
          <Icon name="ph:chat-circle" class="w-3.5 h-3.5" />
          {{ commentCount }} {{ commentCount === 1 ? 'comment' : 'comments' }}
        </button>
      </footer>
    </template>

    <!-- Empty State -->
    <div v-else class="flex-1 flex flex-col items-center justify-center">
      <div class="w-16 h-16 rounded-2xl bg-olympus-sidebar flex items-center justify-center mb-4">
        <Icon name="ph:file-dashed" class="w-8 h-8 text-olympus-text-subtle" />
      </div>
      <h3 class="text-base font-medium text-olympus-text mb-1">No document selected</h3>
      <p class="text-sm text-olympus-text-muted text-center max-w-[250px]">
        Select a document from the list to view its contents
      </p>
    </div>
  </div>
</template>

<script setup lang="ts">
import { h, defineComponent } from 'vue'
import type { DocumentItem } from '../types'
import type { SaveStatus } from '../useDocumentAutosave'
import Icon from '@/components/shared/Icon.vue'
import Skeleton from '@/components/shared/Skeleton.vue'
import DocViewerHeader from './doc-viewer/DocViewerHeader.vue'
import TipTapEditor from './TipTapEditor.vue'

type DocViewerSize = 'sm' | 'md' | 'lg'
withDefaults(defineProps<{
  document?: DocumentItem | null
  size?: DocViewerSize
  commentCount: number
  commentsOpen: boolean
  loading?: boolean
  error?: boolean
  missing?: boolean
  readOnly?: boolean
  saveStatus?: SaveStatus
}>(), {
  document: null,
  size: 'md',
  loading: false,
  readOnly: false,
  saveStatus: 'idle',
})

const emit = defineEmits<{
  retry: []
  delete: []
  toggleComments: []
  openComments: []
  'update:title': [title: string]
  resetAppearance: []
  contentChange: [content: string]
  versionHistory: []
  'update:color': [color: string | null]
  'update:icon': [icon: string | null]
}>()

// Skeleton Component
const DocViewerSkeleton = defineComponent({
  name: 'DocViewerSkeleton',
  setup() {
    return () => h('div', { class: 'flex-1 animate-pulse' }, [
      h('div', { class: 'border-b border-olympus-border px-8 py-4' }, [
        h('div', { class: 'flex items-center justify-between' }, [
          h('div', { class: 'space-y-2' }, [
            h(Skeleton, { customClass: 'h-8 w-64' }),
            h('div', { class: 'flex items-center gap-3' }, [
              h(Skeleton, { variant: 'avatar', customClass: 'w-6 h-6' }),
              h(Skeleton, { customClass: 'h-4 w-24' }),
              h(Skeleton, { customClass: 'h-4 w-32' }),
            ]),
          ]),
          h('div', { class: 'flex items-center gap-2' }, [
            h(Skeleton, { customClass: 'h-10 w-10 rounded-lg' }),
            h(Skeleton, { customClass: 'h-10 w-10 rounded-lg' }),
          ]),
        ]),
      ]),
      h('div', { class: 'px-8 py-6 max-w-3xl mx-auto space-y-6' }, [
        h(Skeleton, { customClass: 'h-10 w-3/4' }),
        h('div', { class: 'space-y-3' }, [
          h(Skeleton, { customClass: 'h-4 w-full' }),
          h(Skeleton, { customClass: 'h-4 w-full' }),
          h(Skeleton, { customClass: 'h-4 w-5/6' }),
        ]),
        h(Skeleton, { customClass: 'h-8 w-1/2' }),
        h('div', { class: 'space-y-3' }, [
          h(Skeleton, { customClass: 'h-4 w-full' }),
          h(Skeleton, { customClass: 'h-4 w-4/5' }),
          h(Skeleton, { customClass: 'h-4 w-full' }),
          h(Skeleton, { customClass: 'h-4 w-3/4' }),
        ]),
        h(Skeleton, { customClass: 'h-40 w-full rounded-xl' }),
      ]),
    ])
  },
})
</script>
