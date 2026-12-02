<template>
  <Slideover :open="!!file" @update:open="open => { if (!open) $emit('close') }">
    <template #header>
      <div class="flex items-center gap-3 min-w-0">
        <FileIcon :mime-type="file?.mime_type ?? undefined" :is-folder="file?.kind === 'folder'" class="w-5 h-5 shrink-0" />
        <DialogTitle class="font-medium text-olympus-text truncate">{{ file?.name }}</DialogTitle>
        <DialogDescription class="sr-only">File preview and details</DialogDescription>
      </div>
    </template>

    <div v-if="file" class="space-y-6">
      <!-- Preview -->
      <p v-if="loading" class="text-sm text-neutral-500">Loading preview…</p>
      <p v-else-if="previewError" role="alert" class="text-sm text-neutral-500">{{ previewError }}</p>
      <div v-else-if="file.mime_type?.startsWith('image/')" class="rounded-lg overflow-hidden bg-olympus-sidebar">
        <img :src="previewUrl" :alt="file.name" class="max-w-full max-h-80 mx-auto object-contain" />
      </div>

      <div v-else-if="file.mime_type === 'application/pdf'" class="rounded-lg overflow-hidden bg-olympus-sidebar h-96">
        <iframe :src="previewUrl" title="PDF preview" class="w-full h-full border-0" />
      </div>

      <div v-else-if="file.mime_type?.startsWith('text/')" class="rounded-lg bg-olympus-bg p-4 max-h-96 overflow-auto">
        <pre class="text-xs text-olympus-text whitespace-pre-wrap font-mono">{{ textContent }}</pre>
      </div>

      <div v-else class="flex flex-col items-center gap-3 py-8">
        <FileIcon :mime-type="file.mime_type ?? undefined" class="w-16 h-16 text-neutral-300 dark:text-neutral-600" />
        <p class="text-sm text-olympus-text-muted">Preview not available</p>
      </div>

      <!-- Actions -->
      <div class="flex gap-2">
        <a
          v-if="file.download_url"
          :href="file.download_url"
          download
          class="flex-1 flex items-center justify-center gap-2 px-4 py-2 rounded-lg bg-olympus-text text-olympus-surface text-sm font-medium hover:opacity-90 transition-opacity"
        >
          <Icon name="ph:download-simple" class="w-4 h-4" />
          Download
        </a>
        <button
          v-if="writable"
          aria-label="Delete file"
          class="px-4 py-2 rounded-lg border border-red-200 dark:border-red-800 text-red-600 dark:text-red-400 text-sm hover:bg-red-50 dark:hover:bg-red-900/20 transition-colors"
          @click="$emit('delete', file)"
        >
          <Icon name="ph:trash" class="w-4 h-4" />
        </button>
      </div>

      <!-- General Info -->
      <div>
        <span class="text-[11px] font-semibold uppercase tracking-wider text-olympus-text-subtle">General</span>
        <div class="mt-2 space-y-2.5 text-sm">
          <div class="flex justify-between">
            <span class="text-olympus-text-muted">Kind</span>
            <span class="text-olympus-text">{{ file.mime_type || 'Unknown' }}</span>
          </div>
          <div v-if="file.size_bytes !== null" class="flex justify-between">
            <span class="text-olympus-text-muted">Size</span>
            <span class="text-olympus-text">{{ formatSize(file.size_bytes) }}</span>
          </div>
          <div class="flex justify-between">
            <span class="text-olympus-text-muted">Where</span>
            <span class="text-olympus-text font-mono text-xs">{{ path }}</span>
          </div>
        </div>
      </div>

      <!-- Dates -->
      <div>
        <span class="text-[11px] font-semibold uppercase tracking-wider text-olympus-text-subtle">More Info</span>
        <div class="mt-2 space-y-2.5 text-sm">
          <div class="flex justify-between">
            <span class="text-olympus-text-muted">Created</span>
            <span class="text-olympus-text">{{ formatDate(file.created_at) }}</span>
          </div>
          <div class="flex justify-between">
            <span class="text-olympus-text-muted">Modified</span>
            <span class="text-olympus-text">{{ formatDate(file.updated_at) }}</span>
          </div>
          <div class="flex justify-between">
            <span class="text-olympus-text-muted">Owner</span>
            <span class="text-olympus-text">{{ file.owner?.name || 'Unknown' }}</span>
          </div>
        </div>
      </div>
    </div>
  </Slideover>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue'
import { DialogDescription, DialogTitle } from 'reka-ui'
import Slideover from '@/components/shared/Slideover.vue'
import FileIcon from './FileIcon.vue'
import Icon from '@/components/shared/Icon.vue'
import { useRuntime } from '@/session/runtime'
import type { WorkspaceFile } from '../../types'

const props = defineProps<{
  workspaceId?: string
  file: WorkspaceFile | null
  path: string
  writable: boolean
}>()

defineEmits<{
  close: []
  delete: [file: WorkspaceFile]
}>()

const { api } = useRuntime()
const textContent = ref('')

const formatSize = (bytes: number): string => {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

const formatDate = (date: string | null): string => {
  if (!date) return '—'
  return new Date(date).toLocaleDateString(undefined, {
    year: 'numeric', month: 'short', day: 'numeric',
    hour: '2-digit', minute: '2-digit',
  })
}

// Fetch attachment bytes for in-place display. Object URLs are revoked and
// obsolete requests aborted when the user switches the preview.
const previewUrl = ref<string>()
const previewError = ref('')
const loading = ref(false)

watch([() => props.workspaceId, () => props.file], async ([workspace, file], _, onCleanup) => {
  textContent.value = ''
  previewUrl.value = undefined
  previewError.value = ''
  loading.value = false
  const mime = file?.mime_type
  if (!workspace || !file?.download_url || !mime || !(mime.startsWith('text/') || mime.startsWith('image/') || mime === 'application/pdf')) return

  const request = new AbortController()
  let objectUrl: string | undefined
  onCleanup(() => {
    request.abort()
    if (objectUrl) URL.revokeObjectURL(objectUrl)
  })
  loading.value = true

  try {
    const params = { path: { workspace, file: file.id } }
    const signal = request.signal
    // Resolve bytes against the configured API origin with the current
    // credentials. The resource URL is reserved for browser navigation.
    const isText = mime.startsWith('text/')
    const { data } = await api.GET('/workspaces/{workspace}/files/{file}/download', {
      params, signal, parseAs: isText ? 'text' : 'blob',
    })
    if (signal.aborted) return
    // The transport throws on failed responses. A successful response with
    // Content-Length: 0 skips parsing and represents an empty preview.
    const content = data ?? (isText ? '' : new Blob())
    if (typeof content === 'string') {
      textContent.value = content
    } else {
      // Only trusted preview types reach DOM sinks, even if a storage adapter
      // omits the Content-Type when returning the attachment.
      objectUrl = URL.createObjectURL(new Blob([content], { type: mime }))
      previewUrl.value = objectUrl
    }
  } catch {
    if (!request.signal.aborted) previewError.value = 'Could not load preview.'
  } finally {
    if (!request.signal.aborted) loading.value = false
  }
}, { immediate: true })
</script>
