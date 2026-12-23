<template>
  <div class="h-full flex flex-col bg-olympus-surface">
    <!-- Header -->
    <TableHeader
      v-if="table"
      :table="table"
      :key="headerRevision"
      @update:name="handleUpdateName"
      @update:description="handleUpdateDescription"
      @update:icon="handleUpdateIcon"
      @export="handleExport"
      @import="handleImport"
      @duplicate="handleDuplicateTable"
      @delete="showDeleteConfirm = true"
    />

    <!-- Loading Header Placeholder -->
    <div v-else class="shrink-0 px-6 py-4 border-b border-neutral-200 dark:border-neutral-700">
      <div class="flex items-center gap-4">
        <div class="w-11 h-11 rounded-xl bg-neutral-100 dark:bg-neutral-800 animate-pulse" />
        <div class="space-y-2">
          <div class="h-5 w-32 bg-neutral-100 dark:bg-neutral-800 rounded animate-pulse" />
          <div class="h-4 w-48 bg-neutral-100 dark:bg-neutral-800 rounded animate-pulse" />
        </div>
      </div>
    </div>

    <!-- Toolbar (combined with tabs) -->
    <div v-if="table" class="shrink-0 px-6 py-2 border-b border-neutral-200 dark:border-neutral-700 bg-neutral-50 dark:bg-neutral-800/50 flex items-center gap-3 overflow-x-auto">
      <!-- View Tabs -->
      <div class="flex items-center gap-1">
        <span v-if="!views.length" class="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-md bg-white dark:bg-neutral-700 text-sm font-medium text-neutral-900 dark:text-white shadow-sm">
          <Icon name="ph:table" class="w-4 h-4" />
          Grid
        </span>
        <button
          v-for="view in views"
          :key="view.id"
          type="button"
          :class="[
            'flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-sm font-medium transition-all',
            activeViewId === view.id
              ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm'
              : 'text-neutral-600 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-white/50 dark:hover:bg-neutral-700/50',
          ]"
          @click="handleSelectView(view.id)"
        >
          <Icon :name="getViewIcon(view.type)" class="w-4 h-4" />
          <span>{{ view.name }}</span>
        </button>

        <!-- Add View -->
        <DropdownMenu :items="addViewOptions">
          <button
            type="button"
            aria-label="Add view"
            class="flex items-center gap-1 px-2 py-1.5 rounded-md text-sm text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-white/50 dark:hover:bg-neutral-700/50 transition-all"
          >
            <Icon name="ph:plus" class="w-4 h-4" />
          </button>
        </DropdownMenu>
      </div>

      <div class="w-px h-5 bg-neutral-300 dark:bg-neutral-600" />

      <!-- Search -->
      <SearchInput
        v-model="searchQuery"
        placeholder="Search..."
        class="min-w-32 flex-1"
      />

      <Button
        variant="ghost"
        size="sm"
        :icon-left="showTrash ? 'ph:table' : 'ph:trash'"
        class="shrink-0"
        @click="toggleTrash"
      >
        {{ showTrash ? 'Back to rows' : 'Trash' }}
      </Button>

      <!-- Selection Actions -->
      <template v-if="!showTrash && selectedRowIds.length > 0 && (!activeView || activeView.type === 'grid')">
        <div class="w-px h-5 bg-neutral-300 dark:bg-neutral-600" />
        <div class="flex items-center gap-2">
          <span class="text-sm text-neutral-600 dark:text-neutral-300">
            {{ selectedRowIds.length }} selected
          </span>
          <Button variant="ghost" size="sm" icon-left="ph:trash" icon-only aria-label="Trash selected rows" @click="confirmBulkDelete" />
        </div>
      </template>
    </div>

    <!-- Table Grid -->
    <div class="flex-1 overflow-auto">
      <div v-if="loading" class="flex items-center justify-center h-full">
        <Icon name="ph:spinner" class="w-8 h-8 animate-spin text-neutral-400" />
      </div>

      <div v-else-if="loadError || !table" class="flex items-center justify-center h-full">
        <div class="text-center">
          <Icon name="ph:warning" class="w-12 h-12 text-neutral-300 dark:text-neutral-600 mx-auto mb-3" />
          <p class="text-neutral-500 dark:text-neutral-400" role="alert">{{ isUnavailableResource(loadError) ? 'Table not found.' : loadError?.message ?? 'Table not found' }}</p>
          <Button v-if="loadError" variant="ghost" size="sm" @click="retry">Try again</Button>
          <RouterLink :to="{ name: 'tables' }" class="text-sm text-neutral-900 dark:text-white hover:underline mt-2 inline-block">
            Back to Tables
          </RouterLink>
        </div>
      </div>

      <div v-else-if="showTrash" class="p-6">
        <p v-if="!filteredRows.length" class="text-neutral-500 dark:text-neutral-400">No trashed rows</p>
        <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-700">
          <li v-for="row in filteredRows" :key="row.id" class="flex items-center justify-between gap-3 py-2">
            <span class="truncate text-sm text-neutral-700 dark:text-neutral-200">{{ rowLabel(row) }}</span>
            <Button size="sm" variant="outline" :disabled="actions.pending.value" @click="restoreRow(row.id)">Restore</Button>
          </li>
        </ul>
      </div>

      <TableGrid
        v-else-if="!activeView || activeView.type === 'grid'"
        ref="tableGridRef"
        v-model:sort="rowSort"
        :columns="visibleColumns"
        :rows="filteredRows"
        @update-cell="edits.update"
        @delete-row="handleDeleteRow"
        @update-column="handleUpdateColumn"
        @delete-column="handleDeleteColumn"
        @edit-column="handleEditColumn"
        @selection-change="handleSelectionChange"
        @add-row="handleAddRow"
        @add-column="showAddColumnModal = true"
      />

      <TableKanban
        v-else-if="activeView.type === 'kanban'"
        :columns="visibleColumns"
        :rows="filteredRows"
        :config="activeView.config ?? undefined"
        @update-cell="edits.update"
        @delete-row="handleDeleteRow"
        @add-row="handleAddRow"
        @config-change="(config: DataTableViewConfig) => handleViewConfigChange(activeView!.id, config)"
      />

      <TableGallery
        v-else-if="activeView.type === 'gallery'"
        :columns="visibleColumns"
        :rows="filteredRows"
        :config="activeView.config ?? undefined"
        @update-cell="edits.update"
        @delete-row="handleDeleteRow"
        @add-row="handleAddRow"
        @config-change="(config: DataTableViewConfig) => handleViewConfigChange(activeView!.id, config)"
      />

      <TableCalendar
        v-else-if="activeView.type === 'calendar'"
        :columns="visibleColumns"
        :rows="filteredRows"
        :config="activeView.config ?? undefined"
        @delete-row="handleDeleteRow"
        @add-row="handleAddRow"
        @config-change="(config: DataTableViewConfig) => handleViewConfigChange(activeView!.id, config)"
      />
    </div>

    <!-- Footer with row count -->
    <div v-if="table && !loading" class="shrink-0 flex items-center justify-between gap-2 px-6 py-2 border-t border-neutral-200 dark:border-neutral-700 bg-neutral-50 dark:bg-neutral-800/50">
      <span class="text-xs text-neutral-500 dark:text-neutral-400">
        {{ filteredRows.length }} {{ filteredRows.length === 1 ? 'row' : 'rows' }}
      </span>
      <div v-if="hasPrevious || hasNext" class="flex items-center gap-2">
        <Button size="sm" variant="ghost" :disabled="!hasPrevious" @click="changePage(-1)">Previous</Button>
        <Button size="sm" variant="ghost" :disabled="!hasNext" @click="changePage(1)">Next</Button>
      </div>
    </div>

    <!-- Add Column Modal -->
    <ColumnTypeModal
      v-if="showAddColumnModal"
      @close="showAddColumnModal = false"
      @save="handleAddColumn"
    />

    <!-- Edit Column Modal -->
    <ColumnTypeModal
      v-if="showEditColumnModal && columnToEdit"
      :column="columnToEdit"
      @close="showEditColumnModal = false; columnToEdit = null"
      @save="handleSaveColumnEdit"
    />

    <CellConflictDialog
      v-if="conflict"
      :conflict="conflict"
      :column="columns.find(column => column.id === conflict?.edit.column)"
      @resolve="edits.resolve"
    />

    <!-- Bulk Delete Confirmation -->
    <ConfirmDialog
      :open="showBulkDeleteConfirm"
      title="Delete Rows"
      :description="`Are you sure you want to delete ${selectedRowIds.length} selected rows? You can restore them from Trash.`"
      variant="danger"
      confirm-label="Delete Rows"
      @confirm="handleBulkDelete"
      @update:open="showBulkDeleteConfirm = false"
    />

    <!-- Delete Table Confirmation -->
    <ConfirmDialog
      :open="showDeleteConfirm"
      title="Move table to trash"
      :description="`Move '${table?.name}' to trash? Its rows, columns, and views will be kept.`"
      variant="danger"
      confirm-label="Move to trash"
      @confirm="handleDeleteTable"
      @update:open="showDeleteConfirm = false"
    />
  </div>
</template>

<script setup lang="ts">
import { isUnavailableResource } from '@/api/errors'
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useToast } from '@/composables/useToast'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import SearchInput from '@/components/shared/SearchInput.vue'
import ConfirmDialog from '@/components/shared/ConfirmDialog.vue'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import TableHeader from './TableHeader.vue'
import TableGrid from './TableGrid.vue'
import TableKanban from './TableKanban.vue'
import TableGallery from './TableGallery.vue'
import TableCalendar from './TableCalendar.vue'
import ColumnTypeModal from './ColumnTypeModal.vue'
import CellConflictDialog from './CellConflictDialog.vue'
import { useTableRows, useTableSchema } from '../queries'
import { useTableActions } from '../mutations'
import { sortRows, type RowSort } from './sortRows'
import { useCellEdits } from './useCellEdits'
import type { DataTableColumn, DataTableRow, DataTableView, DataTableViewConfig, DataTableViewType, Schema } from '../types'

const props = defineProps<{ tableId: string }>()
const route = useRoute()
const router = useRouter()
const toast = useToast()
const schema = useTableSchema(() => props.tableId)
const actions = useTableActions(() => props.tableId)
const edits = useCellEdits(actions.updateRow)
const conflict = computed(() => edits.conflicts.value[0])
const table = schema.table.data
const columns = computed(() => schema.columns.data.value ?? [])
const views = computed(() => schema.views.data.value ?? [])
const activeViewId = ref<string | null>(null)
const activeView = computed(() => views.value.find(view => view.id === activeViewId.value) ?? views.value[0])
const searchQuery = ref('')
const search = ref('')
const cursor = ref<string>()
const showTrash = ref(false)
const rowSort = ref<RowSort | null>(null)
const sortedPage = ref(0)
const sorting = computed(() => !showTrash.value && (!activeView.value || activeView.value.type === 'grid') && !!rowSort.value)
const pageSize = 50
const rows = useTableRows(() => props.tableId, () => ({
  cursor: cursor.value,
  search: search.value || undefined,
  state: showTrash.value ? 'trashed' : 'live',
  all: sorting.value || (!showTrash.value && !!activeView.value && activeView.value.type !== 'grid'),
}))
const sortedRows = computed(() => {
  const values = rows.data.value?.data ?? []
  const sort = sorting.value ? rowSort.value : null
  const column = sort && columns.value.find(column => sort.column === column.id)
  return sort && column ? sortRows(values, column, sort.direction) : values
})
const filteredRows = computed(() => edits.withPending(sorting.value
  ? sortedRows.value.slice(sortedPage.value * pageSize, (sortedPage.value + 1) * pageSize)
  : sortedRows.value))
const meta = computed(() => rows.data.value?.meta)
const hasPrevious = computed(() => sorting.value ? sortedPage.value > 0 : !!meta.value?.prev_cursor)
const hasNext = computed(() => sorting.value ? sortedRows.value.length > (sortedPage.value + 1) * pageSize : !!meta.value?.next_cursor)
const visibleColumns = computed(() => columns.value.filter(col => !activeView.value?.hidden_columns?.includes(col.id)))
const loading = computed(() => [schema.table, schema.columns, schema.views, rows].some(query => query.isPending.value))
const loadError = computed(() => schema.table.error.value ?? schema.columns.error.value ?? schema.views.error.value ?? rows.error.value)
const headerRevision = ref(0)
const showAddColumnModal = ref(false)
const showEditColumnModal = ref(false)
const columnToEdit = ref<DataTableColumn | null>(null)
const selectedRowIds = ref<string[]>([])
const showBulkDeleteConfirm = ref(false)
const showDeleteConfirm = ref(false)
const tableGridRef = ref<InstanceType<typeof TableGrid> | null>(null)

const viewTypeIcons: Record<DataTableViewType, string> = {
  grid: 'ph:table',
  kanban: 'ph:kanban',
  gallery: 'ph:squares-four',
  calendar: 'ph:calendar',
}
const getViewIcon = (type: DataTableViewType) => viewTypeIcons[type]
const addViewOptions = [
  [
    { label: 'Grid View', icon: viewTypeIcons.grid, click: () => handleAddView('grid') },
    { label: 'Kanban View', icon: viewTypeIcons.kanban, click: () => handleAddView('kanban') },
    { label: 'Gallery View', icon: viewTypeIcons.gallery, click: () => handleAddView('gallery') },
    { label: 'Calendar View', icon: viewTypeIcons.calendar, click: () => handleAddView('calendar') },
  ],
]

watch(searchQuery, (value, _, onCleanup) => {
  const timer = window.setTimeout(() => { search.value = value.trim() }, 200)
  onCleanup(() => window.clearTimeout(timer))
})
watch([search, showTrash, activeViewId, rowSort], () => {
  cursor.value = undefined
  sortedPage.value = 0
  clearSelection()
})
watch([cursor, sortedPage], clearSelection)
watch(sortedRows, (values) => {
  if (sorting.value && sortedPage.value * pageSize >= values.length) {
    sortedPage.value = Math.max(0, Math.ceil(values.length / pageSize) - 1)
  } else if (!loading.value && cursor.value && !values.length && meta.value?.prev_cursor == null) {
    // Deleting the last row of the last server page can leave an empty cursor.
    cursor.value = undefined
  }
})
watch([() => route.params.ws, () => props.tableId], () => {
  activeViewId.value = null
  rowSort.value = null
  showTrash.value = false
  search.value = searchQuery.value = ''
  cursor.value = undefined
  showAddColumnModal.value = showEditColumnModal.value = showDeleteConfirm.value = showBulkDeleteConfirm.value = false
  columnToEdit.value = null
  clearSelection()
})

function changePage(direction: -1 | 1) {
  if (sorting.value) sortedPage.value += direction
  else cursor.value = (direction === -1 ? meta.value?.prev_cursor : meta.value?.next_cursor) ?? undefined
}

function toggleTrash() {
  showTrash.value = !showTrash.value
  clearSelection()
}

function clearSelection() {
  selectedRowIds.value = []
  tableGridRef.value?.clearSelection()
}

function retry() {
  for (const query of [schema.table, schema.columns, schema.views, rows]) {
    if (query.isError.value) void query.refetch()
  }
}

async function updateMetadata(body: Schema['TableUpdate']) {
  if (!await actions.updateTable(body).catch(() => undefined)) headerRevision.value++
}
const handleUpdateName = (name: string) => updateMetadata({ name })
const handleUpdateDescription = (description: string) => updateMetadata({ description })
const handleUpdateIcon = (icon: string) => updateMetadata({ icon })
const handleExport = (format: 'csv' | 'json') => actions.exportTable(format).catch(() => undefined)

async function handleImport(file: File, format: 'csv' | 'json') {
  const result = await actions.importRows(file, format).catch(() => undefined)
  if (result) {
    cursor.value = undefined
    toast.success(`Imported ${result.imported_count} ${result.imported_count === 1 ? 'row' : 'rows'}`)
  }
}

function handleSelectView(id: string) {
  activeViewId.value = id
  clearSelection()
}

async function handleAddView(type: DataTableViewType) {
  const config: DataTableViewConfig = {}
  if (type === 'kanban') config.group_by_column_id = columns.value.find(col => ['select', 'multiselect'].includes(col.type))?.id
  if (type === 'calendar') config.date_column_id = columns.value.find(col => col.type === 'date')?.id
  if (type === 'gallery') config.title_column_id = columns.value.find(col => col.type === 'text')?.id
  const name = `${type.charAt(0).toUpperCase()}${type.slice(1)} View`
  const currentTable = props.tableId
  const view = await actions.createView({ name, type, config }).catch(() => undefined)
  if (view && currentTable === props.tableId) handleSelectView(view.id)
}

async function handleViewConfigChange(viewId: string, config: DataTableViewConfig) {
  const view: DataTableView | undefined = views.value.find(view => view.id === viewId)
  if (view) await actions.updateView(viewId, { config: { ...view.config, ...config } }).catch(() => undefined)
}

async function handleDeleteTable() {
  const tableId = props.tableId
  const workspace = route.params.ws
  const result = await actions.deleteTable(tableId).catch(() => undefined)
  if (result && !result.data && workspace === route.params.ws && tableId === props.tableId) await router.push({ name: 'tables' })
}

async function handleDuplicateTable() {
  const tableId = props.tableId
  const workspace = route.params.ws
  const copy = await actions.duplicateTable().catch(() => undefined)
  if (copy && workspace === route.params.ws && tableId === props.tableId) await router.push({ name: 'table', params: { tableId: copy.id } })
}

async function handleAddRow() {
  const data = Object.fromEntries(columns.value.map(column => [
    column.id, column.type === 'checkbox' ? false : column.type === 'number' ? 0 : column.type === 'multiselect' ? [] : '',
  ]))
  if (await actions.createRow({ data }).catch(() => undefined)) cursor.value = undefined
}

const handleDeleteRow = (rowId: string) => actions.deleteRow(rowId).catch(() => undefined)
const restoreRow = (rowId: string) => actions.restoreRow(rowId).catch(() => undefined)

function rowLabel(row: DataTableRow) {
  const value = columns.value.map(column => row.data[column.id]).find(value => value !== null && value !== undefined && value !== '')
  return value == null ? 'Empty row' : String(value)
}

async function handleAddColumn(body: Schema['TableColumnCreate']) {
  if (await actions.createColumn(body).catch(() => undefined)) showAddColumnModal.value = false
}
function handleEditColumn(column: DataTableColumn) {
  columnToEdit.value = column
  showEditColumnModal.value = true
}
async function handleSaveColumnEdit(body: Schema['TableColumnCreate']) {
  const column = columnToEdit.value
  if (column && await actions.updateColumn(column.id, body).catch(() => undefined)) {
    showEditColumnModal.value = false
    columnToEdit.value = null
  }
}
const handleUpdateColumn = (id: string, patch: Schema['TableColumnUpdate']) => actions.updateColumn(id, patch).catch(() => undefined)
const handleDeleteColumn = (id: string) => actions.deleteColumn(id).catch(() => undefined)

function handleSelectionChange(ids: string[]) {
  selectedRowIds.value = ids
}
function confirmBulkDelete() {
  showBulkDeleteConfirm.value = true
}
async function handleBulkDelete() {
  if (await actions.trashRows([...selectedRowIds.value]).catch(() => undefined)) {
    clearSelection()
    showBulkDeleteConfirm.value = false
  }
}
</script>
