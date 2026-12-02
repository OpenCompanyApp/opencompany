<template>
  <SettingsSection title="Danger Zone" icon="ph:warning" variant="danger">
    <div class="space-y-3">
      <div v-for="action in actions" :key="action.key" class="border-b border-neutral-100 dark:border-neutral-800">
        <div class="flex items-center justify-between gap-2 py-2">
          <div>
            <p class="text-sm font-medium text-neutral-900 dark:text-white">{{ action.title }}</p>
            <p class="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">{{ action.description }}</p>
          </div>
          <button
            type="button"
            class="shrink-0 rounded-md px-3 py-1.5 text-xs font-medium text-red-600 transition-colors hover:bg-red-50 dark:text-red-400 dark:hover:bg-red-900/20"
            :disabled="dangerLoading !== null"
            @click="confirmDangerAction(action.key, action.title, action.confirmMessage)"
          >
            <span v-if="dangerLoading === action.key" class="flex items-center gap-1">
              <Icon name="ph:spinner" class="size-3.5 animate-spin" />
              {{ action.loadingLabel }}
            </span>
            <template v-else>{{ action.buttonLabel }}</template>
          </button>
        </div>
      </div>
    </div>

    <!-- Action Result Banner -->
    <div
      v-if="actionResult"
      role="status"
      class="mt-4 p-2.5 rounded-lg text-xs flex items-center gap-2 border"
      :class="actionResult.error
        ? 'bg-red-50 dark:bg-red-900/10 border-red-200 dark:border-red-800/30 text-red-700 dark:text-red-400'
        : 'bg-green-50 dark:bg-green-900/10 border-green-200 dark:border-green-800/30 text-green-700 dark:text-green-400'"
    >
      <Icon :name="actionResult.error ? 'ph:warning' : 'ph:check-circle'" class="w-3.5 h-3.5 shrink-0" />
      <span class="flex-1">{{ actionResult.message }}</span>
      <button type="button" class="shrink-0 opacity-60 hover:opacity-100" aria-label="Dismiss action result" @click="actionResult = null">
        <Icon name="ph:x" class="w-3 h-3" />
      </button>
    </div>
  </SettingsSection>

  <!-- Danger Confirmation Modal -->
  <Modal v-model:open="showDangerModal" :title="dangerModalTitle">
    <template #default>
      <p class="text-sm text-neutral-600 dark:text-neutral-400">{{ dangerModalMessage }}</p>
    </template>
    <template #footer>
      <div class="flex justify-end gap-2">
        <button
          type="button"
          class="px-3 py-1.5 text-sm rounded-md text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800"
          @click="showDangerModal = false"
        >
          Cancel
        </button>
        <button
          type="button"
          class="px-3 py-1.5 text-sm font-medium rounded-md bg-red-600 text-white hover:bg-red-700"
          @click="executeDangerAction"
        >
          Confirm
        </button>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { ref } from 'vue'
import SettingsSection from './SettingsSection.vue'
import Icon from '@/components/shared/Icon.vue'
import Modal from '@/components/shared/Modal.vue'
import { useSettingsCommand } from './mutations'
import type { SettingsCommand } from './types'

const command = useSettingsCommand()

const actions = [
  {
    key: 'pause-agents',
    title: 'Pause All Agents',
    description: 'Immediately pause all running agent tasks.',
    buttonLabel: 'Pause All',
    loadingLabel: 'Pausing...',
    confirmMessage: 'This will immediately pause all running agents. They can be resumed from the Debug section.',
  },
  {
    key: 'reset-memory',
    title: 'Reset Agent Memory',
    description: 'Clear all agent memory and learned behaviors.',
    buttonLabel: 'Reset',
    loadingLabel: 'Resetting...',
    confirmMessage: 'This will clear all agent memory files. This action cannot be undone.',
  },
  {
    key: 'reset-embeddings',
    title: 'Reset Embeddings',
    description: 'Clear all vector embeddings for this workspace. Documents will need to be re-indexed.',
    buttonLabel: 'Reset',
    loadingLabel: 'Resetting...',
    confirmMessage: 'This will delete all document chunks and embedding data for this workspace. You will need to re-index documents for semantic search to work again.',
  },
  {
    key: 'clear-embedding-cache',
    title: 'Clear Embedding Cache',
    description: 'Clear cached embedding vectors. New embeddings will be generated on next use.',
    buttonLabel: 'Clear',
    loadingLabel: 'Clearing...',
    confirmMessage: 'This will clear the embedding cache. New embeddings will be regenerated automatically on next use, which may take some time.',
  },
  {
    key: 'clear-conversation-summaries',
    title: 'Clear Conversation Summaries',
    description: 'Remove all conversation compaction summaries. Conversations will be re-compacted naturally.',
    buttonLabel: 'Clear',
    loadingLabel: 'Clearing...',
    confirmMessage: 'This will remove all conversation summaries. Agents will lose their compacted conversation context. New summaries will be generated during future conversations.',
  },
] satisfies Array<{ key: SettingsCommand; title: string; description: string; buttonLabel: string; loadingLabel: string; confirmMessage: string }>

const showDangerModal = ref(false)
const dangerModalTitle = ref('')
const dangerModalMessage = ref('')
const pendingDangerAction = ref<SettingsCommand>()
const dangerLoading = ref<string | null>(null)
const actionResult = ref<{ message: string, error?: boolean } | null>(null)

function confirmDangerAction(action: SettingsCommand, title: string, message: string) {
  pendingDangerAction.value = action
  dangerModalTitle.value = title
  dangerModalMessage.value = message
  showDangerModal.value = true
}

async function executeDangerAction() {
  showDangerModal.value = false
  const action = pendingDangerAction.value
  if (!action || dangerLoading.value) return
  dangerLoading.value = action
  actionResult.value = null

  try {
    const { result } = await command.mutateAsync(action)
    actionResult.value = { message: result.message }
  } catch (failure) {
    actionResult.value = { message: failure instanceof Error ? failure.message : 'Action failed.', error: true }
  } finally {
    dangerLoading.value = null
  }
}
</script>
