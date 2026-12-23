<template>
  <div class="h-full flex flex-col">
    <!-- Header -->
    <header class="shrink-0 px-6 py-4 border-b border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
      <div class="flex items-center justify-between">
        <div>
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">Tables</h1>
          <p class="text-sm text-neutral-500 dark:text-neutral-400 mt-1">
            Create and manage structured data tables
          </p>
        </div>
        <div class="flex shrink-0 items-center gap-2">
          <WorkspaceTrash area="tables" @restored="retry" />
          <Button @click="showCreateModal = true">
            <Icon name="ph:plus" class="w-4 h-4 mr-1.5" />
            New Table
          </Button>
        </div>
      </div>
    </header>

    <!-- Content -->
    <div class="flex-1 overflow-auto p-6">
      <!-- Loading state -->
      <div v-if="loading" class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
        <div
          v-for="i in 6"
          :key="i"
          class="h-32 bg-neutral-100 dark:bg-neutral-800 rounded-xl animate-pulse"
        />
      </div>

      <div v-else-if="error" class="py-12 text-center" role="alert">
        <p class="mb-3 text-neutral-500 dark:text-neutral-400">{{ error.message }}</p>
        <Button variant="outline" @click="retry">Try again</Button>
      </div>

      <!-- Empty state -->
      <div
        v-else-if="tables.length === 0"
        class="flex flex-col items-center justify-center h-full text-center"
      >
        <div class="w-16 h-16 rounded-full bg-neutral-100 dark:bg-neutral-800 flex items-center justify-center mb-4">
          <Icon name="ph:table" class="w-8 h-8 text-neutral-400" />
        </div>
        <h2 class="text-lg font-medium text-neutral-900 dark:text-white mb-2">
          No tables yet
        </h2>
        <p class="text-neutral-500 dark:text-neutral-400 mb-4 max-w-sm">
          Create your first table to start organizing data. Tables can be used by agents to store and query structured information.
        </p>
        <Button @click="showCreateModal = true">
          <Icon name="ph:plus" class="w-4 h-4 mr-1.5" />
          Create Table
        </Button>
      </div>

      <!-- Tables grid -->
      <div v-else class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
        <div
          v-for="table in tables"
          :key="table.id"
          class="group relative p-4 bg-olympus-elevated rounded-xl border border-neutral-200 dark:border-neutral-700 hover:border-neutral-300 dark:hover:border-neutral-600 transition-colors"
        >
          <!-- Menu button -->
          <div class="absolute top-3 right-3 opacity-100 md:opacity-0 md:group-hover:opacity-100 md:focus-within:opacity-100 transition-opacity">
            <DropdownMenu
              :items="[
                { label: 'Delete', icon: 'ph:trash', color: 'error', click: () => confirmDeleteTable(table) }
              ]"
              side="bottom"
              align="end"
            >
              <button
                type="button"
                class="p-1.5 rounded-lg hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors"
                @click.prevent.stop
              >
                <Icon name="ph:dots-three" class="w-4 h-4 text-neutral-500" />
              </button>
            </DropdownMenu>
          </div>

          <RouterLink
            :to="{ name: 'table', params: { tableId: table.id } }"
            class="block"
          >
            <div class="flex items-start gap-3">
              <div class="w-10 h-10 rounded-lg bg-neutral-100 dark:bg-neutral-700 flex items-center justify-center shrink-0">
                <Icon :name="table.icon || 'ph:table'" class="w-5 h-5 text-neutral-600 dark:text-neutral-300" />
              </div>
              <div class="flex-1 min-w-0">
                <h3 class="font-medium text-neutral-900 dark:text-white group-hover:text-blue-500 transition-colors truncate">
                  {{ table.name }}
                </h3>
                <p v-if="table.description" class="text-sm text-neutral-500 dark:text-neutral-400 mt-1 line-clamp-2">
                  {{ table.description }}
                </p>
              </div>
            </div>

            <div class="flex items-center gap-4 mt-4 pt-3 border-t border-neutral-100 dark:border-neutral-700">
              <div class="flex items-center gap-1.5 text-sm text-neutral-500 dark:text-neutral-400">
                <Icon name="ph:columns" class="w-4 h-4" />
                <span>{{ statsById.get(table.id)?.column_count ?? '—' }} columns</span>
              </div>
              <div class="flex items-center gap-1.5 text-sm text-neutral-500 dark:text-neutral-400">
                <Icon name="ph:rows" class="w-4 h-4" />
                <span>{{ statsById.get(table.id)?.row_count ?? '—' }} rows</span>
              </div>
            </div>
          </RouterLink>
        </div>
      </div>
    </div>

    <!-- Create Table Modal -->
    <TableCreateModal
      v-if="showCreateModal"
      @close="showCreateModal = false"
      :saving="pending"
      @create="handleCreateTable"
    />

    <!-- Delete Table Confirmation -->
    <ConfirmDialog
      :open="!!tableToDelete"
      title="Move table to trash"
      :description="`Move '${tableToDelete?.name}' to trash? Its rows, columns, and views will be kept.`"
      variant="danger"
      confirm-label="Move to trash"
      @confirm="handleDeleteTable"
      @update:open="open => { if (!open && !pending) tableToDelete = null }"
    />
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import ConfirmDialog from '@/components/shared/ConfirmDialog.vue'
import WorkspaceTrash from '@/areas/trash/WorkspaceTrash.vue'
import TableCreateModal from './TableCreateModal.vue'
import { useTableCatalog } from '../queries'
import { useTableActions } from '../mutations'
import type { DataTable, Schema } from '../types'

const route = useRoute()
const catalog = useTableCatalog()
const { pending, createTable, deleteTable } = useTableActions()
const tables = computed(() => catalog.tables.data.value ?? [])
const statsById = computed(() => new Map((catalog.stats.data.value ?? []).map(stat => [stat.id, stat])))
const loading = computed(() => catalog.tables.isPending.value || catalog.stats.isPending.value)
const error = computed(() => catalog.tables.error.value ?? catalog.stats.error.value)
const showCreateModal = ref(false)
const tableToDelete = ref<DataTable | null>(null)

watch(() => route.params.ws, () => {
  showCreateModal.value = false
  tableToDelete.value = null
})

function retry() {
  void catalog.tables.refetch()
  void catalog.stats.refetch()
}

async function handleCreateTable(body: Schema['TableCreate']) {
  const workspace = route.params.ws
  const created = await createTable(body).catch(() => undefined)
  if (created && workspace === route.params.ws) showCreateModal.value = false
}

function confirmDeleteTable(table: DataTable) {
  tableToDelete.value = table
}

async function handleDeleteTable() {
  const table = tableToDelete.value
  if (!table || pending.value) return
  const deleted = await deleteTable(table.id).catch(() => undefined)
  if (deleted) tableToDelete.value = null
}
</script>
