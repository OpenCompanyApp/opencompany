<template>
  <Modal
    v-model:open="isOpen"
    :title="`Configure ${providerMeta.name}`"
    :description="providerMeta.description"
    :icon="providerMeta.icon"
    size="md"
  >
    <form class="space-y-5" @submit.prevent="handleSave">
      <!-- API Key -->
      <div v-if="providerMeta.apiFormat !== 'ollama'" class="space-y-2">
        <label class="block text-sm font-medium text-olympus-text">
          API Key
        </label>
        <div class="relative">
          <input
            v-model="apiKey"
            :placeholder="hasStoredKey ? 'Credential saved' : usesInstallationKey ? 'Using the installation key' : 'Enter API key'"
            :type="showApiKey ? 'text' : 'password'"
            class="w-full px-4 py-2.5 pr-10 bg-olympus-bg border border-olympus-border rounded-lg text-olympus-text placeholder:text-neutral-400 focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors font-mono text-sm"
          />
          <button
            type="button"
            class="absolute right-3 top-1/2 -translate-y-1/2 text-neutral-400 hover:text-olympus-text-muted"
            @click="showApiKey = !showApiKey"
          >
            <Icon :name="showApiKey ? 'ph:eye-slash' : 'ph:eye'" class="w-4 h-4" />
          </button>
        </div>
        <p v-if="usesInstallationKey && !hasStoredKey" class="text-xs text-olympus-text-muted">
          This installation already has a key for {{ providerMeta.name }}. Enter one here only if this workspace should use its own.
        </p>
        <p v-if="providerMeta.apiKeyUrl" class="text-xs text-olympus-text-muted">
          Get your API key from
          <a :href="providerMeta.apiKeyUrl" target="_blank" class="underline hover:text-olympus-text">
            {{ providerMeta.name }}
          </a>
        </p>
      </div>

      <!-- API URL -->
      <div v-if="showUrlField" class="space-y-2">
        <label class="block text-sm font-medium text-olympus-text">
          API URL
        </label>
        <input
          v-model="apiUrl"
          type="url"
          :placeholder="providerMeta.defaultUrl"
          class="w-full px-4 py-2.5 bg-olympus-bg border border-olympus-border rounded-lg text-olympus-text placeholder:text-neutral-400 focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors text-sm"
        />
        <p class="text-xs text-olympus-text-muted">
          Leave default unless using a custom endpoint or proxy
        </p>
      </div>

      <!-- Default Model -->
      <div class="space-y-2">
        <div class="flex items-center justify-between">
          <label class="block text-sm font-medium text-olympus-text">
            Default Model
          </label>
          <button
            type="button"
            class="flex items-center gap-1.5 text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200 transition-colors"
            :disabled="isFetchingModels || !hasCredential"
            @click="refreshModels"
          >
            <Icon name="ph:arrow-clockwise" :class="['w-3.5 h-3.5', isFetchingModels && 'animate-spin']" />
            {{ isFetchingModels ? 'Fetching...' : 'Refresh Models' }}
          </button>
        </div>
        <select
          v-if="availableModels && Object.keys(availableModels).length > 0"
          v-model="defaultModel"
          class="w-full px-4 py-2.5 bg-olympus-bg border border-olympus-border rounded-lg text-olympus-text focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors text-sm"
        >
          <option v-for="(name, id) in availableModels" :key="id" :value="id">
            {{ name }}
          </option>
        </select>
        <p v-else class="text-xs text-olympus-text-muted italic">
          {{ providerMeta.apiFormat === 'ollama'
            ? 'No models found. Make sure Ollama is running, then click "Refresh Models".'
            : 'No models loaded yet. Save your API key, then click "Refresh Models".' }}
        </p>
        <p v-if="fetchResult" :class="['text-xs', fetchResult.success ? 'text-green-600 dark:text-green-400' : 'text-red-600 dark:text-red-400']">
          {{ fetchResult.message }}
        </p>
      </div>

      <!-- Test Connection -->
      <div class="pt-2">
        <Button
          type="button"
          variant="secondary"
          :loading="isTesting"
          :disabled="!hasCredential"
          icon-left="ph:plugs-connected"
          @click="testConnection"
        >
          Test Connection
        </Button>

        <div v-if="testResult" class="mt-3">
          <div
            :class="[
              'p-3 rounded-lg text-sm flex items-start gap-2',
              testResult.success
                ? 'bg-green-50 dark:bg-green-900/20 text-green-700 dark:text-green-400'
                : 'bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400',
            ]"
          >
            <Icon
              :name="testResult.success ? 'ph:check-circle' : 'ph:x-circle'"
              class="w-4 h-4 mt-0.5 shrink-0"
            />
            <span>{{ testResult.message }}</span>
          </div>
        </div>
      </div>

      <!-- Enable/Disable Toggle -->
      <div class="flex items-center justify-between p-4 bg-olympus-bg rounded-lg">
        <div>
          <p :id="`${id}-enable`" class="font-medium text-olympus-text">Enable Integration</p>
          <p :id="`${id}-enable-hint`" class="text-xs text-olympus-text-muted mt-0.5">
            Allow agents to use {{ providerMeta.name }} models
          </p>
        </div>
        <button
          type="button"
          role="switch"
          :aria-checked="enabled"
          :aria-labelledby="`${id}-enable`"
          :aria-describedby="`${id}-enable-hint`"
          :class="[
            'relative w-11 h-6 rounded-full transition-colors',
            enabled ? 'bg-green-500' : 'bg-neutral-300 dark:bg-neutral-600',
          ]"
          @click="enabled = !enabled"
        >
          <span
            :class="[
              'absolute top-0.5 left-0.5 w-5 h-5 bg-white rounded-full transition-transform shadow-sm',
              enabled && 'translate-x-5',
            ]"
          />
        </button>
      </div>
    </form>

    <template #footer>
      <div class="flex items-center justify-end gap-3">
        <Button variant="ghost" @click="isOpen = false">
          Cancel
        </Button>
        <Button
          variant="primary"
          :loading="isSaving"
          :disabled="!hasCredential"
          @click="handleSave"
        >
          Save Configuration
        </Button>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { ref, watch, computed, useId } from 'vue'
import Modal from '@/components/shared/Modal.vue'
import Button from '@/components/shared/Button.vue'
import Icon from '@/components/shared/Icon.vue'
import type { components } from '@/api/schema'
import { useIntegrationQueries } from './queries'
import { useIntegrationMutations } from './mutations'

const queries = useIntegrationQueries()
const mutations = useIntegrationMutations()
const id = useId()

const props = defineProps<{
  integrationId: string
}>()

const isOpen = defineModel<boolean>('open', { default: false })

const emit = defineEmits<{
  saved: [{ enabled: boolean; configured: boolean }]
}>()

// Provider metadata loaded from backend
const providerMeta = ref<{
  name: string
  description: string
  icon: string
  defaultUrl: string
  apiFormat: string | null
  apiKeyUrl: string | null
}>({
  name: '',
  description: '',
  icon: 'ph:gear',
  defaultUrl: '',
  apiFormat: null,
  apiKeyUrl: null,
})

// Show URL field for providers that support custom URLs
const showUrlField = computed(() => {
  const format = providerMeta.value.apiFormat
  return format === 'openai_compat' || format === 'ollama'
})

// Models loaded from backend API
const availableModels = ref<Record<string, string> | null>(null)
const isFetchingModels = ref(false)
const fetchResult = ref<{ success: boolean; message: string } | null>(null)

// Form state
const apiKey = ref('')
const hasStoredKey = ref(false)
const hasInstallationKey = ref(false)
const apiUrl = ref('')
const defaultModel = ref('')
const enabled = ref(false)
const showApiKey = ref(false)

const urlChanged = computed(() => apiUrl.value !== providerMeta.value.defaultUrl)
// The server never sends the installation key to an endpoint the workspace chose.
const usesInstallationKey = computed(() => hasInstallationKey.value && !urlChanged.value)
const hasCredential = computed(() =>
  Boolean(apiKey.value) || hasStoredKey.value || usesInstallationKey.value || providerMeta.value.apiFormat === 'ollama')

// UI state
const isTesting = ref(false)
const isSaving = ref(false)
const testResult = ref<{ success: boolean; message: string } | null>(null)

// Load config when modal opens or integrationId changes
watch([isOpen, () => props.integrationId], async ([open]) => {
  if (open) {
    await loadConfig()
  } else {
    apiKey.value = ''
  }
}, { immediate: true })

const loadConfig = async () => {
  apiKey.value = ''
  hasStoredKey.value = false
  hasInstallationKey.value = false
  apiUrl.value = ''
  defaultModel.value = ''
  availableModels.value = null
  testResult.value = null
  fetchResult.value = null
  enabled.value = false

  try {
    const data = await queries.provider('ai', props.integrationId)
    providerMeta.value = {
      name: data.name,
      description: data.description,
      icon: data.icon,
      defaultUrl: typeof data.config.url === 'string' ? data.config.url : '',
      apiFormat: data.api_format,
      apiKeyUrl: data.api_key_url,
    }
    hasStoredKey.value = data.credentials.api_key ?? false
    hasInstallationKey.value = data.installation_key
    apiUrl.value = typeof data.config.url === 'string' ? data.config.url : ''
    enabled.value = data.enabled
    availableModels.value = data.models
    defaultModel.value = typeof data.config.default_model === 'string'
      ? data.config.default_model
      : Object.keys(data.models)[0] || ''
  } catch (error) {
    testResult.value = { success: false, message: error instanceof Error ? error.message : 'Failed to load configuration.' }
  }
}

const refreshModels = async () => {
  isFetchingModels.value = true
  fetchResult.value = null

  try {
    const { models } = await mutations.discoverModels(props.integrationId)
    availableModels.value = models
    if (!defaultModel.value) defaultModel.value = Object.keys(models)[0] || ''
    fetchResult.value = { success: true, message: `Found ${Object.keys(models).length} model(s)` }
  } catch (error) {
    fetchResult.value = { success: false, message: error instanceof Error ? error.message : 'Failed to fetch models.' }
  } finally {
    isFetchingModels.value = false
  }
}

function providerInput(): components['schemas']['ProviderSettingsInput'] {
  return {
    enabled: enabled.value,
    config: {
      ...(apiKey.value ? { api_key: apiKey.value } : {}),
      // Saving the shown endpoint would detach the workspace from the installation's own URL and key.
      ...(urlChanged.value ? { url: apiUrl.value || null } : {}),
      ...(defaultModel.value ? { default_model: defaultModel.value } : {}),
    },
  }
}

const testConnection = async () => {
  isTesting.value = true
  testResult.value = null

  try {
    await mutations.checkProvider({ kind: 'ai', provider: props.integrationId, body: providerInput() })
    testResult.value = { success: true, message: 'Connection successful' }
  } catch (error) {
    testResult.value = { success: false, message: error instanceof Error ? error.message : 'Failed to test connection.' }
  } finally {
    isTesting.value = false
  }
}

const handleSave = async () => {
  isSaving.value = true

  try {
    const { enabled, configured } = await mutations.updateProvider({
      kind: 'ai', provider: props.integrationId, body: providerInput(),
    })
    emit('saved', { enabled, configured })
    isOpen.value = false
  } catch (error) {
    testResult.value = { success: false, message: error instanceof Error ? error.message : 'Failed to save configuration.' }
  } finally {
    isSaving.value = false
  }
}
</script>
