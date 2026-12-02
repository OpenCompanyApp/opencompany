<template>
  <section class="space-y-2" aria-label="Script source history">
    <h3 class="text-xs font-medium uppercase tracking-wider text-neutral-500 dark:text-neutral-400">Source history</h3>
    <p class="text-xs text-neutral-500 dark:text-neutral-400">Previous bodies are preserved. Loading one only replaces your unsaved editor text; saving requires fresh Ruby validation.</p>
    <p v-if="error" role="alert" class="text-xs text-red-600 dark:text-red-400">{{ error }}</p>
    <p v-if="loading" role="status" class="text-xs text-neutral-500">Loading revisions…</p>
    <Button v-for="revision in revisions" :key="revision.id" size="sm" variant="ghost" class="w-full justify-start" @click="inspect(revision.id)">
      {{ revision.source_digest.slice(0, 8) }} · {{ revision.runtime ?? 'legacy' }} · {{ revision.status }}
    </Button>
    <p v-if="!loading && !error && !revisions.length" class="text-xs text-neutral-500">No preserved revisions.</p>
    <div v-if="page?.meta.prev_cursor || page?.meta.next_cursor" class="flex items-center gap-2">
      <Button size="sm" variant="ghost" :disabled="loading || !page.meta.prev_cursor" @click="cursor = page.meta.prev_cursor ?? undefined">Previous</Button>
      <Button size="sm" variant="ghost" :disabled="loading || !page.meta.next_cursor" @click="cursor = page.meta.next_cursor ?? undefined">Next</Button>
    </div>
    <Modal v-model:open="open" title="Preserved script source" size="lg">
      <p v-if="revisionLoading" role="status" class="text-xs text-neutral-500">Loading source…</p>
      <p v-else-if="revisionError" role="alert" class="text-xs text-red-600 dark:text-red-400">{{ revisionError.message }}</p>
      <template v-else-if="selected">
        <p class="mb-2 text-xs text-neutral-500 dark:text-neutral-400">{{ selected.runtime ?? 'Unknown legacy language' }} · {{ selected.status }} · {{ selected.created_at }}</p>
        <pre class="max-h-96 overflow-auto whitespace-pre-wrap rounded bg-neutral-50 p-3 text-xs text-neutral-800 dark:bg-neutral-900 dark:text-neutral-200">{{ selected.source }}</pre>
        <p class="mt-2 text-xs text-amber-700 dark:text-amber-300">Review before loading. Legacy source is not translated into Ruby. This does not enable or run the routine.</p>
      </template>
      <template #footer>
        <Button v-if="selected" size="sm" variant="primary" @click="loadIntoEditor">Replace editor text with this source</Button>
      </template>
    </Modal>
  </section>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Button from '@/components/shared/Button.vue'
import Modal from '@/components/shared/Modal.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useScriptRevision, useScriptRevisions } from '../queries'

const props = defineProps<{ routineId: string }>()
const emit = defineEmits<{ select: [source: string] }>()
const { id } = useCurrentWorkspace()
const cursor = ref<string>()
const revision = ref<string>()
const open = ref(false)

const { data: page, isPending: loading, error } = useScriptRevisions(id, () => props.routineId, cursor)
const { data: selected, isPending: revisionLoading, error: revisionError } = useScriptRevision(id, () => props.routineId, revision)
const revisions = computed(() => page.value?.data ?? [])

function inspect(key: string) {
  revision.value = key
  open.value = true
}

function loadIntoEditor() {
  if (selected.value) emit('select', selected.value.source)
  open.value = false
}

watch([id, () => props.routineId], () => {
  cursor.value = undefined
  revision.value = undefined
  open.value = false
}, { flush: 'sync' })
</script>
