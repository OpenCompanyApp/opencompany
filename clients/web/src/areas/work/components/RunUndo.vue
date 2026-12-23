<template>
  <section
    v-if="offered || isPending || outcome"
    aria-label="Changes from this run"
    class="mb-6 px-4 py-3 rounded-lg border border-neutral-200 dark:border-neutral-700 text-sm text-neutral-700 dark:text-neutral-300"
  >
    <div class="flex flex-wrap items-center justify-between gap-3">
      <p role="status">{{ outcome ? result : `This run left ${changes(run.undoable_changes)} in documents, tables or lists.` }}</p>
      <Button v-if="!outcome" variant="outline" size="sm" icon-left="ph:arrow-counter-clockwise" @click="confirming = true">
        Undo this run
      </Button>
    </div>
    <ul v-if="skipped.length" class="mt-2 max-h-40 overflow-y-auto space-y-1" aria-label="Skipped changes">
      <li v-for="entry in skipped" :key="entry.key">
        <RouterLink v-if="entry.to" :to="entry.to" class="underline underline-offset-4">{{ entry.label }}</RouterLink>
        <template v-else>{{ entry.label }}</template>
      </li>
    </ul>
    <ConfirmDialog
      v-model:open="confirming"
      title="Undo this run?"
      :description="description"
      icon="ph:arrow-counter-clockwise"
      confirm-label="Undo changes"
      :loading="isPending"
      blocking
      @confirm="undo"
    />
  </section>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { RouterLink, type RouteLocationRaw } from 'vue-router'
import Button from '@/components/shared/Button.vue'
import ConfirmDialog from '@/components/shared/ConfirmDialog.vue'
import { useToast } from '@/composables/useToast'
import { useUndoRun } from '../mutations'
import type { AgentRun, SkippedChange } from '../types'

const props = defineProps<{ run: AgentRun; hasSubtasks: boolean }>()

const toast = useToast()
const { data: outcome, isPending, mutateAsync } = useUndoRun()
const confirming = ref(false)

/** The server counts zero for anyone who may not undo. A run that still works can add changes. */
const offered = computed(() =>
  props.run.undoable_changes > 0 && ['completed', 'failed', 'cancelled'].includes(props.run.status))

const description = computed(() => [
  `This takes back ${changes(props.run.undoable_changes)}.`,
  'Anything edited after the run stays as it is, and so do messages and other actions.',
  ...(props.hasSubtasks ? ['Subtasks keep their own changes.'] : []),
].join(' '))

const result = computed(() => {
  const { reverted = 0, conflicts = [] } = outcome.value ?? {}
  if (!conflicts.length) return reverted ? `${changes(reverted)} undone.` : 'There was nothing left to undo.'
  return `${reverted ? `${changes(reverted)} undone` : 'Nothing was undone'}. ${changes(conflicts.length)} skipped, `
    + 'because the content was edited after the run or can no longer be undone:'
})

/** One entry per document or list item. Rows have no name, so show their table once. */
const skipped = computed(() => {
  const subjects = [...new Map(outcome.value?.conflicts.map(change => [change.subject_id, change])).values()]
  return subjects
    .filter((change, index) => !change.table_id || index === subjects.findIndex(row => row.table_id === change.table_id))
    .map(change => change.table_id
      ? {
          key: change.table_id,
          label: `${count(subjects.filter(row => row.table_id === change.table_id).length, 'row')} in ${change.title}`,
          to: { name: 'table', params: { tableId: change.table_id } },
        }
      : { key: change.subject_id, label: name(change), to: link(change) })
})

function count(total: number, noun: string) {
  return `${total.toLocaleString()} ${noun}${total === 1 ? '' : 's'}`
}

function changes(total: number) {
  return count(total, 'change')
}

function name(change: SkippedChange) {
  if (change.title) return change.title
  const kinds: Record<string, string> = { Document: 'document', ListItem: 'list item', DataTableRow: 'table row' }
  return `A ${kinds[change.subject_type] ?? 'record'} that is no longer available`
}

function link(change: SkippedChange): RouteLocationRaw | undefined {
  return change.subject_type === 'Document' && change.title
    ? { name: 'docs', query: { document: change.subject_id } }
    : undefined
}

async function undo() {
  try {
    await mutateAsync(props.run.id)
  } catch (error) {
    toast.error('Could not undo this run', error instanceof Error ? error.message : undefined)
  }
  confirming.value = false
}
</script>
