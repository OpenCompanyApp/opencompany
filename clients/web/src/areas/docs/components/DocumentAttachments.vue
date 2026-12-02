<template>
  <div class="flex flex-col h-full">
    <!-- Header -->
    <div class="p-4 border-b border-neutral-200 dark:border-neutral-700">
      <div class="flex items-center justify-between">
        <h3 class="font-semibold text-neutral-900 dark:text-white">
          Attachments
          <span class="ml-1 text-sm text-neutral-500">({{ attachments.length }})</span>
        </h3>
        <button
          class="p-1.5 rounded-lg hover:bg-neutral-50 text-neutral-500 transition-colors"
          aria-label="Close attachments"
          @click="$emit('close')"
        >
          <Icon name="ph:x" class="w-4 h-4" />
        </button>
      </div>
    </div>

    <!-- Upload Area -->
    <div v-if="!readOnly" class="p-4 border-b border-neutral-200 dark:border-neutral-700">
      <div
        :class="[
          'relative border-2 border-dashed rounded-lg p-4 text-center transition-colors',
          isDragging
            ? 'border-neutral-400 bg-neutral-50'
            : 'border-neutral-200 hover:border-neutral-300'
        ]"
        @dragover.prevent="isDragging = true"
        @dragleave.prevent="isDragging = false"
        @drop.prevent="handleDrop"
      >
        <input
          ref="fileInputRef"
          type="file"
          multiple
          class="hidden"
          @change="handleFileSelect"
        />
        <Icon name="ph:cloud-arrow-up" class="w-8 h-8 mx-auto text-neutral-400 mb-2" />
        <p class="text-sm text-neutral-500">
          Drag & drop files or
          <button
            type="button"
            class="text-neutral-900 dark:text-white font-medium hover:underline"
            @click="fileInputRef?.click()"
          >
            browse
          </button>
        </p>
        <p class="text-xs text-neutral-400 mt-1">Max {{ formatFileSize(fileLimit) }} per file</p>

        <!-- Upload progress -->
        <div v-if="uploading" class="absolute inset-0 bg-white/80 dark:bg-neutral-900/80 flex items-center justify-center rounded-lg">
          <div class="flex flex-col items-center gap-2">
            <div class="w-8 h-8 border-2 border-neutral-300 border-t-neutral-600 rounded-full animate-spin" />
            <span class="text-sm text-neutral-600">Uploading...</span>
          </div>
        </div>
      </div>
    </div>

    <!-- Attachments List -->
    <div class="flex-1 overflow-y-auto p-3 space-y-2">
      <TransitionGroup
        name="attachment"
        tag="div"
        class="space-y-2"
      >
        <div
          v-for="attachment in attachments"
          :key="attachment.id"
          class="group flex items-center gap-3 p-3 rounded-lg bg-neutral-50 dark:bg-neutral-800 hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors"
        >
          <!-- File icon -->
          <div
            :class="[
              'w-10 h-10 rounded-lg flex items-center justify-center shrink-0',
              getFileTypeColor(attachment.mime_type)
            ]"
          >
            <Icon :name="getFileTypeIcon(attachment.mime_type)" class="w-5 h-5" />
          </div>

          <!-- File info -->
          <div class="flex-1 min-w-0">
            <a
              :href="attachment.download_url"
              target="_blank"
              class="text-sm font-medium text-neutral-900 dark:text-white hover:text-neutral-600 truncate block"
            >
              {{ attachment.name }}
            </a>
            <div class="flex items-center gap-2 text-xs text-neutral-500">
              <span>{{ formatFileSize(attachment.size_bytes) }}</span>
              <span class="text-neutral-300">|</span>
              <span>{{ formatDate(attachment.created_at) }}</span>
            </div>
          </div>

          <!-- Actions -->
          <div class="flex items-center gap-1 md:opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity">
            <a
              :href="attachment.download_url"
              download
              class="p-1.5 rounded-lg hover:bg-neutral-200 text-neutral-500 transition-colors"
              title="Download"
            >
              <Icon name="ph:download-simple" class="w-4 h-4" />
            </a>
            <button
              v-if="!readOnly"
              type="button"
              class="p-1.5 rounded-lg hover:bg-red-100 text-neutral-500 hover:text-red-600 transition-colors"
              title="Delete"
              @click="handleDelete(attachment)"
            >
              <Icon name="ph:trash" class="w-4 h-4" />
            </button>
          </div>
        </div>
      </TransitionGroup>

      <p v-if="query.isError.value" class="text-center py-8 text-red-600 dark:text-red-400 text-sm" role="alert">
        Could not load attachments. <button class="underline" @click="query.refetch()">Retry</button>
      </p>

      <!-- Empty state -->
      <div v-else-if="attachments.length === 0 && !loading" class="text-center py-8 text-neutral-500 text-sm">
        No attachments yet
      </div>

      <!-- Loading state -->
      <div v-if="loading" class="flex items-center justify-center py-8">
        <div class="w-6 h-6 border-2 border-neutral-300 border-t-neutral-600 rounded-full animate-spin" />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import { useClientConfig } from '@/session/runtime'
import { useToast } from '@/composables/useToast'
import { useAttachmentMutations } from '../mutations'
import { useDocumentAttachments } from '../queries'
import type { DocumentAttachment } from '../types'

const props = defineProps<{
  workspaceId: string
  documentId: string
  readOnly?: boolean
}>()

defineEmits<{ close: [] }>()

const toast = useToast()
const { data: config } = useClientConfig()
const mutations = useAttachmentMutations()
const query = useDocumentAttachments(() => props.workspaceId, () => props.documentId)
const attachments = computed(() => [...(query.data.value ?? [])].sort((a, b) => (b.created_at ?? '').localeCompare(a.created_at ?? '')))
const loading = query.isPending
const uploading = ref(false)
const isDragging = ref(false)
const fileInputRef = ref<HTMLInputElement | null>(null)
const fileLimit = computed(() => Math.min(config.value?.uploads.max_file_size_bytes ?? Infinity, 10 * 1024 * 1024))

async function handleFileSelect(event: Event) {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  input.value = ''
  await uploadFiles(files)
}

async function handleDrop(event: DragEvent) {
  isDragging.value = false
  await uploadFiles(Array.from(event.dataTransfer?.files ?? []))
}

async function uploadFiles(files: File[]) {
  if (props.readOnly || uploading.value) return
  const target = { workspace: props.workspaceId, document: props.documentId }
  uploading.value = true
  try {
    for (const file of files) {
      if (file.size > fileLimit.value) {
        toast.error(`File "${file.name}" exceeds the ${formatFileSize(fileLimit.value)} limit`)
        continue
      }
      try {
        await mutations.upload.mutateAsync({ ...target, file })
      } catch (error) {
        toast.error(`Could not upload "${file.name}"`, error instanceof Error ? error.message : undefined)
      }
    }
  } finally {
    uploading.value = false
  }
}

async function handleDelete(attachment: DocumentAttachment) {
  if (!confirm(`Delete "${attachment.name}"?`)) return
  try {
    await mutations.remove.mutateAsync({ workspace: props.workspaceId, document: props.documentId, attachment: attachment.id })
  } catch (error) {
    toast.error('Could not delete attachment', error instanceof Error ? error.message : undefined)
  }
}

const getFileTypeIcon = (mimeType: string): string => {
  if (mimeType.startsWith('image/')) return 'ph:image'
  if (mimeType.startsWith('video/')) return 'ph:video'
  if (mimeType.startsWith('audio/')) return 'ph:music-note'
  if (mimeType.includes('pdf')) return 'ph:file-pdf'
  if (mimeType.includes('word') || mimeType.includes('document')) return 'ph:file-doc'
  if (mimeType.includes('excel') || mimeType.includes('spreadsheet')) return 'ph:file-xls'
  if (mimeType.includes('powerpoint') || mimeType.includes('presentation')) return 'ph:file-ppt'
  if (mimeType.includes('zip') || mimeType.includes('archive') || mimeType.includes('compressed')) return 'ph:file-zip'
  if (mimeType.includes('text') || mimeType.includes('json') || mimeType.includes('javascript')) return 'ph:file-code'
  return 'ph:file'
}

const getFileTypeColor = (mimeType: string): string => {
  if (mimeType.startsWith('image/')) return 'bg-purple-100 text-purple-600'
  if (mimeType.startsWith('video/')) return 'bg-pink-100 text-pink-600'
  if (mimeType.startsWith('audio/')) return 'bg-orange-100 text-orange-600'
  if (mimeType.includes('pdf')) return 'bg-red-100 text-red-600'
  if (mimeType.includes('word') || mimeType.includes('document')) return 'bg-blue-100 text-blue-600'
  if (mimeType.includes('excel') || mimeType.includes('spreadsheet')) return 'bg-green-100 text-green-600'
  if (mimeType.includes('powerpoint') || mimeType.includes('presentation')) return 'bg-amber-100 text-amber-600'
  if (mimeType.includes('zip') || mimeType.includes('archive')) return 'bg-neutral-200 text-neutral-600'
  return 'bg-neutral-100 text-neutral-600'
}

const formatFileSize = (bytes: number): string => {
  if (bytes === 0) return '0 B'
  const k = 1024
  const sizes = ['B', 'KB', 'MB', 'GB']
  const i = Math.floor(Math.log(bytes) / Math.log(k))
  return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`
}

const formatDate = (date: Date | string | null): string => {
  if (!date) return ''
  const d = new Date(date)
  return d.toLocaleDateString('en-US', {
    month: 'short',
    day: 'numeric',
  })
}

// Load attachments when document changes
</script>

<style scoped>
.attachment-enter-active,
.attachment-leave-active {
  transition: all 0.2s ease;
}

.attachment-enter-from,
.attachment-leave-to {
  opacity: 0;
  transform: translateX(-10px);
}
</style>
