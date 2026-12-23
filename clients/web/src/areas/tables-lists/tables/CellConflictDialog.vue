<template>
  <Modal
    :open="true"
    title="This cell was changed"
    :description="`Someone else changed ${column ? `“${column.name}”` : 'this cell'} while you were editing it.`"
    @close="emit('resolve', 'theirs')"
  >
    <dl class="divide-y divide-neutral-200 dark:divide-neutral-700 text-sm">
      <div v-for="side in sides" :key="side.label" class="flex gap-4 py-3">
        <dt class="w-24 shrink-0 text-neutral-500 dark:text-neutral-400">{{ side.label }}</dt>
        <dd class="min-w-0 flex-1 whitespace-pre-wrap break-words text-neutral-900 dark:text-white">{{ side.value }}</dd>
      </div>
    </dl>
    <template #footer>
      <div class="flex justify-end gap-2">
        <Button variant="secondary" @click="emit('resolve', 'theirs')">Keep theirs</Button>
        <Button @click="emit('resolve', 'mine')">Use mine</Button>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import Button from '@/components/shared/Button.vue'
import Modal from '@/components/shared/Modal.vue'
import type { DataTableColumn } from '../types'
import { formatCellValue } from './formatCellValue'
import type { CellConflict } from './useCellEdits'

const props = defineProps<{
  conflict: CellConflict
  column?: DataTableColumn
}>()

const emit = defineEmits<{
  resolve: [keep: 'theirs' | 'mine']
}>()

const sides = computed(() => {
  const { edit, current } = props.conflict
  return [
    { label: 'Their value', value: formatCellValue(current.data[edit.column], props.column?.type) },
    { label: 'Your value', value: formatCellValue(edit.value, props.column?.type) },
  ]
})
</script>
