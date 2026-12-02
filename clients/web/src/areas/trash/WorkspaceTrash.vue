<template>
  <Button size="sm" variant="ghost" icon-left="ph:trash" @click="open = true">Trash</Button>
  <Modal v-model:open="open" :title="titles[area]" size="lg">
    <p v-if="error" role="alert" class="mb-3 text-sm text-red-600 dark:text-red-400">{{ error }}</p>
    <div v-if="confirmation" class="space-y-4">
      <p class="text-sm text-neutral-700 dark:text-neutral-200">
        Permanently remove <strong>{{ confirmation.entry.name }}</strong> and its contents?
        Your workspace may require approval.
      </p>
      <div class="flex justify-end gap-2">
        <Button size="sm" variant="ghost" :disabled="busy" @click="confirmation = null; error = ''">Cancel</Button>
        <Button size="sm" variant="danger" :loading="busy" @click="purge">Confirm purge</Button>
      </div>
    </div>
    <template v-else>
      <p v-if="isPending" role="status" class="text-sm text-neutral-500">Loading trash…</p>
      <div v-else-if="loadError && !entries.length" role="alert" class="space-y-2 text-sm text-neutral-500">
        <p>{{ loadError.message }}</p>
        <Button size="sm" variant="ghost" @click="refetch()">Try again</Button>
      </div>
      <p v-else-if="!entries.length" class="text-sm text-neutral-500">Trash is empty.</p>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-700">
        <li v-for="entry in entries" :key="entry.id" class="flex flex-wrap items-center justify-between gap-2 py-3">
          <div class="min-w-0">
            <p class="break-words text-sm font-medium text-neutral-900 dark:text-white">{{ entry.name }}</p>
            <p v-if="entry.purge_in_progress" class="text-xs text-neutral-500 dark:text-neutral-400">Permanent removal started</p>
            <p v-else-if="entry.purge_approval_id" class="text-xs text-amber-700 dark:text-amber-400">Purge approval pending</p>
            <p v-else-if="entry.expired_awaiting_purge_approval" class="text-xs text-amber-700 dark:text-amber-400">Expired, awaiting purge approval</p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <Button v-if="writable && !entry.purge_in_progress" size="sm" variant="ghost" :disabled="busy" @click="restore(entry)">
              Restore
            </Button>
            <RouterLink
              v-if="entry.purge_approval_id"
              :to="{ name: 'approval', params: { ws: workspace?.slug, id: entry.purge_approval_id } }"
              class="text-sm font-medium text-neutral-700 underline dark:text-neutral-200"
              @click="open = false"
            >
              View approval
            </RouterLink>
            <Button v-else-if="writable" size="sm" variant="ghost" :disabled="busy" @click="confirm(entry)">
              {{ entry.purge_in_progress ? 'Retry purge' : 'Purge' }}
            </Button>
          </div>
        </li>
      </ul>
      <Button v-if="hasNextPage" size="sm" variant="ghost" :loading="isFetchingNextPage" @click="fetchNextPage()">Load more</Button>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { computed, ref, toRef, watch } from 'vue'
import Button from '@/components/shared/Button.vue'
import Modal from '@/components/shared/Modal.vue'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useToast } from '@/composables/useToast'
import { trashKey, useTrash, type TrashArea, type TrashEntry } from './queries'

const props = defineProps<{ area: TrashArea }>()
const emit = defineEmits<{ restored: [] }>()
const titles = { files: 'Files trash', tables: 'Tables trash', routines: 'Routines trash' }

const { api, queries } = useRuntime()
const { id, role, workspace } = useCurrentWorkspace()
const toast = useToast()
const open = ref(false)
const busy = ref(false)
const error = ref('')
const confirmation = ref<{ entry: TrashEntry; key: string } | null>(null)
const writable = computed(() => !!role.value && role.value !== 'viewer')
const { data, isPending, error: loadError, refetch, hasNextPage, fetchNextPage, isFetchingNextPage } = useTrash(toRef(props, 'area'), open)
const entries = computed(() => data.value?.pages.flatMap(page => page.data) ?? [])

watch(id, () => { open.value = false })
watch(open, isOpen => {
  if (!isOpen) {
    confirmation.value = null
    error.value = ''
  }
})

function confirm(entry: TrashEntry) {
  error.value = ''
  // Retain the key while this intent is open, including after a lost response.
  confirmation.value = { entry, key: crypto.randomUUID() }
}

async function purge() {
  const workspaceId = id.value
  const intent = confirmation.value
  if (!workspaceId || !intent || busy.value) return
  const path = { workspace: workspaceId }
  const header = { 'Idempotency-Key': intent.key }
  const item = intent.entry.id
  busy.value = true
  error.value = ''
  try {
    const response = await (props.area === 'files'
      ? api.DELETE('/workspaces/{workspace}/files/{file}/purge', { params: { path: { ...path, file: item }, header } })
      : props.area === 'tables'
        ? api.DELETE('/workspaces/{workspace}/tables/{table}/purge', { params: { path: { ...path, table: item }, header } })
        : api.DELETE('/workspaces/{workspace}/routines/{routine}/purge', { params: { path: { ...path, routine: item }, header } }))
    if (response.data) {
      // Show the server's committed acceptance immediately, then refresh in
      // case a responder has already answered or this was a receipt replay.
      const key = [...trashKey(workspaceId), props.area] as const
      const approvalId = response.data.approval.id
      queries.setQueryData<typeof data.value>(key, previous => previous && ({
        ...previous,
        pages: previous.pages.map(page => ({
          ...page,
          data: page.data.map(entry => entry.id === item ? { ...entry, purge_approval_id: approvalId } : entry),
        })),
      }))
    } else if (workspaceId === id.value) {
      toast.success('Permanently removed')
    }
    if (workspaceId === id.value && confirmation.value === intent) confirmation.value = null
    await queries.invalidateQueries({ queryKey: trashKey(workspaceId) })
  } catch (failure) {
    if (workspaceId === id.value && confirmation.value === intent) {
      error.value = failure instanceof Error ? failure.message : 'Could not purge this entry.'
    }
  } finally {
    busy.value = false
  }
}

async function restore(entry: TrashEntry) {
  const workspaceId = id.value
  if (!workspaceId || busy.value) return
  const path = { workspace: workspaceId }
  busy.value = true
  error.value = ''
  try {
    switch (props.area) {
      case 'files': await api.POST('/workspaces/{workspace}/files/{file}/restore', { params: { path: { ...path, file: entry.id } } }); break
      case 'tables': await api.POST('/workspaces/{workspace}/tables/{table}/restore', { params: { path: { ...path, table: entry.id } } }); break
      case 'routines': await api.POST('/workspaces/{workspace}/routines/{routine}/restore', { params: { path: { ...path, routine: entry.id } } })
    }
    await queries.invalidateQueries({ queryKey: trashKey(workspaceId) })
    if (workspaceId === id.value) {
      toast.success('Restored from trash')
      emit('restored')
    }
  } catch (failure) {
    if (workspaceId === id.value) error.value = failure instanceof Error ? failure.message : 'Could not restore this entry.'
  } finally {
    busy.value = false
  }
}
</script>
