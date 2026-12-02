<template>
  <Modal
    v-model:open="isOpen"
    :title="disk ? 'Edit Disk' : 'Add Storage Disk'"
    icon="ph:hard-drives"
    size="md"
  >
    <div class="space-y-4">
      <SettingsField label="Name">
        <input
          v-model="form.name"
          type="text"
          class="settings-input"
          placeholder="e.g. S3 Production"
        />
      </SettingsField>

      <SettingsField label="Driver">
        <select v-model="form.driver" class="settings-input" :disabled="!!disk">
          <option value="local">Local</option>
          <option v-if="form.driver === 'public'" value="public">Public</option>
          <option value="s3">Amazon S3</option>
          <option value="sftp">SFTP</option>
        </select>
      </SettingsField>

      <div v-if="needsConfiguration && !configurationLoaded" class="py-4 text-sm">
        <p v-if="configurationError" role="alert" class="text-red-600 dark:text-red-400">{{ configurationError.message }}</p>
        <p v-else role="status" class="text-neutral-500 dark:text-neutral-400">Loading disk configuration…</p>
        <button v-if="configurationError" type="button" class="mt-2 underline" @click="loadConfiguration()">Try again</button>
      </div>

      <!-- S3 Config -->
      <template v-else-if="form.driver === 's3'">
        <SettingsField label="Access Key">
          <input v-model="form.config.key" type="password" class="settings-input" :placeholder="configuration?.has_key ? '••••••••' : 'AWS Access Key ID'" autocomplete="new-password" />
        </SettingsField>
        <SettingsField label="Secret Key">
          <input v-model="form.config.secret" type="password" class="settings-input" :placeholder="configuration?.has_secret ? '••••••••' : 'AWS Secret Access Key'" autocomplete="new-password" />
        </SettingsField>
        <SettingsField label="Region">
          <input v-model="form.config.region" type="text" class="settings-input" placeholder="us-east-1" />
        </SettingsField>
        <SettingsField label="Bucket">
          <input v-model="form.config.bucket" type="text" class="settings-input" placeholder="my-bucket" />
        </SettingsField>
        <SettingsField label="Endpoint" description="Custom endpoint for S3-compatible services (e.g. MinIO, DigitalOcean Spaces).">
          <input v-model="form.config.endpoint" type="url" class="settings-input" placeholder="https://s3.example.com" />
        </SettingsField>
      </template>

      <!-- SFTP Config -->
      <template v-else-if="form.driver === 'sftp'">
        <SettingsField label="Host">
          <input v-model="form.config.host" type="text" class="settings-input" placeholder="sftp.example.com" />
        </SettingsField>
        <SettingsField label="Port">
          <input v-model="form.config.port" type="text" inputmode="numeric" class="settings-input" placeholder="22" />
        </SettingsField>
        <SettingsField label="Username">
          <input v-model="form.config.username" type="text" class="settings-input" placeholder="user" />
        </SettingsField>
        <SettingsField label="Password">
          <input v-model="form.config.password" type="password" class="settings-input" :placeholder="configuration?.has_password ? '••••••••' : 'Password'" autocomplete="new-password" />
        </SettingsField>
        <SettingsField label="Root Path" description="Base directory on the server for file storage.">
          <input v-model="form.config.root" type="text" class="settings-input" placeholder="/var/files" />
        </SettingsField>
      </template>
    </div>

    <template #footer>
      <div class="flex items-center justify-between">
        <button
          type="button"
          v-if="disk"
          class="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-neutral-300 dark:border-neutral-600 text-neutral-700 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors disabled:opacity-40"
          :disabled="testing || saving"
          @click="handleTest"
        >
          <Icon :name="testing ? 'ph:spinner' : 'ph:plugs-connected'" :class="['w-3.5 h-3.5', testing && 'animate-spin']" />
          {{ testResult ? testResult : 'Test Connection' }}
        </button>
        <div v-else />
        <div class="flex gap-2">
          <button
          type="button"
            class="px-4 py-1.5 rounded-lg text-xs font-medium text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors"
            @click="isOpen = false"
          >
            Cancel
          </button>
          <button
          type="button"
            class="px-4 py-1.5 rounded-lg bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 text-xs font-medium hover:opacity-90 transition-opacity disabled:opacity-40"
            :disabled="!canSave || saving || testing"
            @click="handleSave"
          >
            {{ saving ? 'Saving...' : (disk ? 'Save' : 'Create') }}
          </button>
        </div>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { ref, reactive, computed, watch, watchEffect, onScopeDispose } from 'vue'
import Modal from '@/components/shared/Modal.vue'
import Icon from '@/components/shared/Icon.vue'
import SettingsField from './SettingsField.vue'
import { useDiskChange } from './mutations'
import { useStorageDiskConfiguration } from './queries'
import { useToast } from '@/composables/useToast'
import type { CreateDisk, DiskConfigPatch, WorkspaceDisk } from './types'

const props = defineProps<{
  disk: WorkspaceDisk | null
}>()

const emit = defineEmits<{
  saved: []
}>()

const isOpen = defineModel<boolean>('open', { default: false })
const { mutateAsync } = useDiskChange()
const needsConfiguration = computed(() => props.disk?.driver === 's3' || props.disk?.driver === 'sftp')
const diskId = computed(() => needsConfiguration.value ? props.disk?.id ?? '' : '')
const { data: configuration, error: configurationError, refetch: loadConfiguration } = useStorageDiskConfiguration(diskId, isOpen)
const configurationLoaded = ref(false)
const toast = useToast()

const saving = ref(false)
const testing = ref(false)
const testResult = ref('')
let testTimer: ReturnType<typeof setTimeout> | undefined
onScopeDispose(() => clearTimeout(testTimer))

let createIntent: { payload: string; key: string } | undefined

const form = reactive({
  name: '',
  driver: 'local',
  config: {} as DiskConfigPatch,
})

const canSave = computed(() => {
  if (!form.name.trim() || (needsConfiguration.value && !configurationLoaded.value)) return false
  if (form.driver === 's3') {
    return Boolean(
      (form.config.key || configuration.value?.has_key) &&
      (form.config.secret || configuration.value?.has_secret) &&
      form.config.region?.trim() && form.config.bucket?.trim(),
    )
  }
  if (form.driver === 'sftp') return Boolean(form.config.host?.trim() && form.config.username?.trim())
  return true
})

watch(isOpen, (open) => {
  clearTimeout(testTimer)
  testResult.value = ''
  createIntent = undefined
  configurationLoaded.value = false
  if (!open) {
    // Drop newly typed credentials from the form as soon as the modal closes.
    form.config = {}
    return
  }
  const disk = props.disk
  form.name = disk?.name ?? ''
  form.driver = disk?.driver ?? 'local'
  form.config = {}
}, { immediate: true })

// Hydrate exactly once per open dialog. Background refreshes may update the
// cache while the user is editing, but must never overwrite that draft.
watchEffect(() => {
  const data = configuration.value
  if (!isOpen.value || !needsConfiguration.value || configurationLoaded.value || !data) return

  form.config = form.driver === 's3'
    ? { region: data.region ?? undefined, bucket: data.bucket ?? undefined, endpoint: data.endpoint ?? undefined }
    : { host: data.host ?? undefined, username: data.username ?? undefined, port: data.port ?? undefined, root: data.root ?? undefined }
  configurationLoaded.value = true
})

/** Send only fields for the selected adapter. A blank credential preserves the stored value. */
function diskConfig(): DiskConfigPatch | undefined {
  const { key, secret, region, bucket, endpoint, host, port, username, password, root } = form.config
  const clearable = (value: string | null | undefined) => value === '' ? null : value
  if (form.driver === 's3') return { key: key || undefined, secret: secret || undefined, region, bucket, endpoint: clearable(endpoint) }
  if (form.driver === 'sftp') return { host, port: clearable(port), username, password: password || undefined, root: clearable(root) }
}

async function handleSave() {
  if (!canSave.value || saving.value) return
  saving.value = true
  const config = diskConfig()
  const name = form.name.trim()
  const disk = props.disk
  try {
    if (disk) {
      await mutateAsync({ kind: 'edit', disk: disk.id, body: { name, config } })
      toast.success('Disk updated.')
    } else if (form.driver === 'local' || form.driver === 's3' || form.driver === 'sftp') {
      const body: CreateDisk = { name, driver: form.driver, config }
      const payload = JSON.stringify(body)
      // A retry of the same draft reuses its key if the first response was lost.
      if (createIntent?.payload !== payload) createIntent = { payload, key: crypto.randomUUID() }
      await mutateAsync({ kind: 'create', key: createIntent.key, body })
      toast.success('Disk created.')
    }
    emit('saved')
  } catch (failure) {
    toast.error(failure instanceof Error ? failure.message : 'Failed to save disk.')
  } finally {
    saving.value = false
  }
}

async function handleTest() {
  if (!props.disk || testing.value) return
  testing.value = true
  clearTimeout(testTimer)
  testResult.value = ''
  try {
    await mutateAsync({ kind: 'test', disk: props.disk.id })
    testResult.value = 'Connected!'
  } catch (failure) {
    testResult.value = failure instanceof Error ? failure.message : 'Connection failed.'
  } finally {
    testing.value = false
    testTimer = setTimeout(() => { testResult.value = '' }, 3000)
  }
}
</script>

<style scoped>
.settings-input {
  width: 100%;
  padding: 0.5rem 1rem;
  border-radius: 0.75rem;
  border: 1px solid;
  font-size: 0.875rem;
  transition: border-color 0.15s;
  outline: none;
  background-color: rgb(250 250 250);
  border-color: rgb(229 229 229);
  color: rgb(23 23 23);
}

:is(.dark) .settings-input {
  background-color: rgb(38 38 38);
  border-color: rgb(64 64 64);
  color: white;
}

.settings-input:focus {
  border-color: rgb(163 163 163);
}
</style>
