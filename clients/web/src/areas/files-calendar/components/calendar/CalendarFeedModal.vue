<template>
  <Modal :open="true" size="md" title="Calendar Feeds" @close="$emit('close')">
    <div class="space-y-6">
      <!-- ICS Feed URLs -->
      <div>
        <div class="flex items-center justify-between mb-3">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white">
            Subscribe from external apps
          </h3>
          <Button v-if="writable" size="sm" :disabled="creating" @click="handleCreateFeed">
            <Icon name="ph:plus" class="w-3.5 h-3.5 mr-1" />
            New Feed
          </Button>
        </div>
        <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
          Use these URLs to subscribe to your calendar from Google Calendar, Apple Calendar, or other apps.
        </p>

        <div v-if="loading" class="text-sm text-neutral-400 py-4 text-center">
          Loading feeds...
        </div>

        <div v-else-if="loadError" role="alert" class="text-sm text-neutral-500 py-4 text-center">
          Could not load feeds. <button class="underline" @click="refetch()">Try again</button>
        </div>

        <div v-else-if="feeds.length === 0" class="text-sm text-neutral-400 py-4 text-center">
          No feeds yet. Create one to get a subscription URL.
        </div>

        <div v-else class="space-y-2">
          <div
            v-for="feed in feeds"
            :key="feed.id"
            class="flex items-center gap-2 p-2.5 bg-neutral-50 dark:bg-neutral-800/50 rounded-lg"
          >
            <Icon name="ph:rss" class="w-4 h-4 text-neutral-400 shrink-0" />
            <div class="flex-1 min-w-0">
              <div class="text-sm font-medium text-neutral-900 dark:text-white truncate">
                {{ feed.name }}
              </div>
              <div class="text-xs text-neutral-400 dark:text-neutral-500 truncate font-mono">
                {{ feed.url }}
              </div>
            </div>
            <button
              type="button"
              class="p-1.5 rounded hover:bg-neutral-200 dark:hover:bg-neutral-700 transition-colors"
              title="Copy URL"
              @click="copyUrl(feed.url)"
            >
              <Icon
                :name="copiedId === feed.id ? 'ph:check' : 'ph:copy'"
                class="w-4 h-4 text-neutral-500"
              />
            </button>
            <button
              type="button"
              class="p-1.5 rounded hover:bg-red-100 dark:hover:bg-red-900/20 transition-colors"
              v-if="writable"
              :disabled="deleting"
              title="Delete feed"
              @click="handleDeleteFeed(feed.id)"
            >
              <Icon name="ph:trash" class="w-4 h-4 text-red-400" />
            </button>
          </div>
        </div>
      </div>

      <!-- Divider -->
      <div v-if="writable" class="border-t border-neutral-200 dark:border-neutral-700" />

      <!-- Import from URL -->
      <div v-if="writable">
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-2">
          Import from ICS URL
        </h3>
        <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
          Import events from an external calendar by pasting its ICS feed URL.
        </p>
        <div class="flex gap-2">
          <Input
            v-model="importUrl"
            placeholder="https://example.com/calendar.ics"
            class="flex-1"
          />
          <Button
            :disabled="!importUrl || importing"
            @click="handleImportFromUrl"
          >
            {{ importing ? 'Importing...' : 'Import' }}
          </Button>
        </div>
        <p v-if="importResult" class="text-xs mt-2" :class="importResult.success ? 'text-green-600 dark:text-green-400' : 'text-red-500'">
          {{ importResult.message }}
        </p>
      </div>
    </div>

    <template #footer>
      <div class="flex justify-end">
        <Button variant="secondary" @click="$emit('close')">
          Close
        </Button>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { computed, onScopeDispose, ref } from 'vue'
import Modal from '@/components/shared/Modal.vue'
import Button from '@/components/shared/Button.vue'
import Input from '@/components/shared/Input.vue'
import Icon from '@/components/shared/Icon.vue'
import { useToast } from '@/composables/useToast'
import { useCalendarFeeds } from '../../queries'
import { useCalendarMutations } from '../../mutations'

defineProps<{ writable: boolean }>()
defineEmits<{ close: [] }>()

const { data, isPending: loading, isError: loadError, refetch } = useCalendarFeeds()
const { createFeed, deleteFeed, importUrl: importFromUrl } = useCalendarMutations()
const notice = useToast()
const feeds = computed(() => data.value ?? [])
const creating = createFeed.isPending
const deleting = deleteFeed.isPending
const importing = importFromUrl.isPending
const copiedId = ref<string | null>(null)
const importUrl = ref('')
const importResult = ref<{ success: boolean; message: string } | null>(null)
let copyTimer: ReturnType<typeof setTimeout>

async function handleCreateFeed() {
  try {
    await createFeed.mutateAsync('My Calendar')
  } catch (error) {
    notice.error(error instanceof Error ? error.message : 'Could not create feed.')
  }
}

async function handleDeleteFeed(id: string) {
  try {
    await deleteFeed.mutateAsync(id)
  } catch (error) {
    notice.error(error instanceof Error ? error.message : 'Could not delete feed.')
  }
}

async function copyUrl(url: string) {
  try {
    await navigator.clipboard.writeText(url)
    copiedId.value = feeds.value.find(feed => feed.url === url)?.id ?? null
    clearTimeout(copyTimer)
    copyTimer = setTimeout(() => { copiedId.value = null }, 2000)
  } catch {
    notice.error('Could not copy subscription URL.')
  }
}

async function handleImportFromUrl() {
  if (!importUrl.value.trim()) return
  importResult.value = null
  try {
    const { imported_count } = await importFromUrl.mutateAsync(importUrl.value.trim())
    importResult.value = {
      success: true,
      message: `Successfully imported ${imported_count} event(s).`,
    }
    importUrl.value = ''
  } catch (error) {
    importResult.value = { success: false, message: error instanceof Error ? error.message : 'Failed to import from URL.' }
  }
}

onScopeDispose(() => clearTimeout(copyTimer))
</script>
