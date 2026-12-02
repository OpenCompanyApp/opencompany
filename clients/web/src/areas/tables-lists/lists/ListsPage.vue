<template>
  <div class="h-full flex">
    <!-- Project sidebar -->
    <div class="hidden md:block w-64 shrink-0">
      <ListsProjectList
        :tasks="listItems"
        :selected-id="selectedProjectId"
        @select="handleProjectSelect"
        @create-project="openCreateProjectModal"
        @rename-project="handleRenameProject"
        @delete-project="handleDeleteProject"
      />
    </div>

    <!-- Main Content -->
    <div class="flex-1 flex flex-col min-w-0">
      <!-- Header -->
      <header class="px-4 md:px-6 py-3 md:py-0 md:h-14 border-b border-neutral-200 dark:border-neutral-700 flex flex-col md:flex-row md:items-center gap-3 bg-white dark:bg-neutral-900 shrink-0">
      <div class="flex items-center justify-between md:gap-4">
        <div class="flex items-center gap-3 md:gap-4">
          <h1 class="text-xl font-bold text-neutral-900 dark:text-white">Lists</h1>
          <div class="hidden md:flex items-center gap-2 text-sm text-neutral-500 dark:text-neutral-300">
            <span>{{ itemCounts.total }} items</span>
            <span class="text-neutral-200 dark:text-neutral-600">/</span>
            <span class="text-green-400">{{ itemCounts.done }} done</span>
          </div>
        </div>
        <button
          type="button"
          class="md:hidden p-1.5 rounded-md text-neutral-500 hover:bg-neutral-100 dark:hover:bg-neutral-800"
          aria-label="Projects"
          @click="mobileProjectsOpen = true"
        >
          <Icon name="ph:folder" class="w-5 h-5" />
        </button>
        <!-- Mobile: New item button -->
        <button
          class="md:hidden flex items-center gap-2 px-3 py-1.5 bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 text-sm font-medium rounded-lg disabled:opacity-40 disabled:cursor-not-allowed"
          :disabled="!selectedProjectId"
          :title="selectedProjectId ? '' : 'Select a project first'"
          @click="openCreateModal()"
        >
          <Icon name="ph:plus-bold" class="w-4 h-4" />
          <span>New</span>
        </button>
      </div>
      <div class="flex items-center gap-3 overflow-x-auto md:overflow-visible md:ml-auto pb-1 md:pb-0 -mx-4 px-4 md:mx-0 md:px-0">
        <ListsItemFilters
          v-model:filter="currentFilter"
          v-model:view="currentView"
        />
        <button
          class="p-1.5 text-neutral-400 dark:text-neutral-500 hover:text-neutral-700 dark:hover:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 rounded-md transition-colors shrink-0"
          title="Manage statuses"
          @click="statusManagerOpen = true"
        >
          <Icon name="ph:gear" class="w-4 h-4" />
        </button>
        <button
          class="hidden md:flex items-center gap-2 px-3 py-1.5 bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 text-sm font-medium rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors shrink-0 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-neutral-900 dark:disabled:hover:bg-white"
          :disabled="!selectedProjectId"
          :title="selectedProjectId ? '' : 'Select a project first'"
          @click="openCreateModal()"
        >
          <Icon name="ph:plus-bold" class="w-4 h-4" />
          <span>New Item</span>
        </button>
      </div>
    </header>

    <div v-if="loading" class="flex flex-1 items-center justify-center" role="status" aria-label="Loading lists">
      <Icon name="ph:spinner" class="w-6 h-6 animate-spin text-neutral-400" />
    </div>
    <div v-else-if="loadError" class="p-6 text-center" role="alert">
      <p class="mb-3 text-neutral-500 dark:text-neutral-400">{{ loadError.message }}</p>
      <Button variant="outline" @click="retry">Try again</Button>
    </div>

    <!-- Board View -->
    <ListsItemBoard
      v-else-if="currentView === 'board'"
      :tasks="filteredItems"
      :statuses="displayStatuses"
      :can-create="!!selectedProjectId"
      class="flex-1"
      @update="handleItemUpdate"
      @task-click="openItemDetail"
      @add-task="openCreateModal"
    />

    <!-- List View -->
    <ListsListView
      v-else-if="currentView === 'list'"
      :items="filteredItems"
      :statuses="displayStatuses"
      :can-create="!!selectedProjectId"
      @select="openItemDetail"
      @update="handleQuickUpdate"
      @create="handleQuickCreate"
    />

    <!-- Item Detail Drawer -->
    <ListsItemDetail
      v-if="selectedItem"
      v-model:open="itemDetailOpen"
      :task="selectedItem"
      :statuses="displayStatuses"
      :comments="itemComments"
      :loading-comments="data.comments.isPending.value"
      :comments-error="data.comments.error.value"
    />

    <!-- Item Create Modal -->
    <ListsItemCreateModal
      v-model:open="createModalOpen"
      :initial-status="createInitialStatus"
      :statuses="statuses"
      :parent-id="selectedProjectId"
      :users="users"
      :channels="channels"
      :creating="actions.pending.value"
      @created="handleItemCreated"
    />

    <Modal v-model:open="mobileProjectsOpen" title="Projects">
      <ListsProjectList
        compact
        :tasks="listItems"
        :selected-id="selectedProjectId"
        @select="handleProjectSelect"
        @create-project="openCreateProjectModal"
        @rename-project="handleRenameProject"
        @delete-project="handleDeleteProject"
      />
    </Modal>

    <!-- Create Project Modal -->
    <Modal v-model:open="createProjectModalOpen" title="New Project">
      <form @submit.prevent="handleCreateProject" class="space-y-4">
        <div>
          <label for="new-project-name" class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
            Project Name
          </label>
          <input
            id="new-project-name"
            v-model="newProjectName"
            type="text"
            placeholder="Enter project name..."
            class="w-full px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
            autofocus
          />
        </div>
        <div class="flex justify-end gap-2">
          <button
            type="button"
            class="px-4 py-2 text-sm font-medium text-neutral-600 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white transition-colors"
            @click="createProjectModalOpen = false"
          >
            Cancel
          </button>
          <button
            type="submit"
            :disabled="actions.pending.value || !newProjectName.trim()"
            class="px-4 py-2 text-sm font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
          >
            Create Project
          </button>
        </div>
      </form>
    </Modal>

    <!-- Status Manager Modal -->
    <StatusManager
      v-model:open="statusManagerOpen"
      :statuses="statuses"
    />
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { useRoute } from 'vue-router'
import ListsItemFilters from './TaskFilters.vue'
import ListsItemBoard from './TaskBoard.vue'
import ListsItemDetail from './TaskDetail.vue'
import ListsItemCreateModal from './TaskCreateModal.vue'
import ListsProjectList from './ProjectList.vue'
import ListsListView from './ListsListView.vue'
import StatusManager from './StatusManager.vue'
import Button from '@/components/shared/Button.vue'
import Icon from '@/components/shared/Icon.vue'
import Modal from '@/components/shared/Modal.vue'
import { useLists } from '../queries'
import { useListActions } from '../mutations'
import { moveItem, threadComments, visibleStatuses } from '../listPresentation'
import { presentAssignee, type ListItem, type ListItemStatus, type Schema } from '../types'

const route = useRoute()
const itemId = ref<string | null>(null)
const data = useLists(itemId)
const actions = useListActions()

const currentFilter = ref('all')
const currentView = ref<'list' | 'board'>('list')
const itemDetailOpen = ref(false)
const createModalOpen = ref(false)
const createInitialStatus = ref<ListItemStatus>()
const statusManagerOpen = ref(false)
const selectedProjectId = ref<string | null>(null)
const createProjectModalOpen = ref(false)
const mobileProjectsOpen = ref(false)
const newProjectName = ref('')

const users = computed(() => (data.assignees.data.value ?? []).map(presentAssignee))
const people = computed(() => new Map(users.value.map(user => [user.id, user])))
const channels = computed(() => data.channels.data.value ?? [])
const statuses = computed(() => data.statuses.data.value ?? [])
const listItems = computed<ListItem[]>(() => (data.items.data.value ?? []).map(item => ({
  ...item,
  assignee: item.assignee_id ? people.value.get(item.assignee_id) : undefined,
  collaborators: item.collaborator_ids.flatMap(id => people.value.get(id) ?? []),
})))
const displayStatuses = computed(() => visibleStatuses(statuses.value, listItems.value))
const selectedItem = computed(() => listItems.value.find(item => item.id === itemId.value))
const itemComments = computed(() => threadComments(data.comments.data.value ?? [], people.value))
const listQueries = [data.items, data.statuses, data.assignees, data.channels]
const loading = computed(() => listQueries.some(query => query.isPending.value))
const loadError = computed(() => listQueries.find(query => query.isError.value)?.error.value)

const filteredItems = computed(() => listItems.value.filter(item => {
  if (item.is_folder || (selectedProjectId.value && item.parent_id !== selectedProjectId.value)) return false
  if (currentFilter.value === 'agents') return item.assignee?.type === 'agent'
  if (currentFilter.value === 'humans') return item.assignee?.type === 'human'
  return true
}))

const doneSlugs = computed(() => new Set(displayStatuses.value.filter(status => status.is_done).map(status => status.slug)))
const itemCounts = computed(() => ({
  total: filteredItems.value.length,
  done: filteredItems.value.filter(item => doneSlugs.value.has(item.status)).length,
}))

watch(itemDetailOpen, (open) => {
  if (!open) itemId.value = null
})
watch(() => route.params.ws, () => {
  itemId.value = selectedProjectId.value = null
  itemDetailOpen.value = createModalOpen.value = createProjectModalOpen.value = mobileProjectsOpen.value = statusManagerOpen.value = false
})
watch(listItems, (items) => {
  if (selectedProjectId.value && !items.some(item => item.id === selectedProjectId.value)) selectedProjectId.value = null
})

function retry() {
  for (const query of listQueries) {
    if (query.isError.value) void query.refetch()
  }
}

async function handleItemUpdate(itemId: string, newStatus: ListItemStatus, newIndex: number) {
  const positions = moveItem(listItems.value, filteredItems.value, itemId, newStatus, newIndex)
  if (positions.length) await actions.reorderItems(positions).catch(() => undefined)
}

const handleQuickUpdate = (id: string, body: Schema['ListItemUpdate']) => actions.updateItem(id, body).catch(() => undefined)

async function handleQuickCreate(body: { title: string; status: ListItemStatus }) {
  if (!selectedProjectId.value || actions.pending.value) return
  await actions.createItem({ ...body, parent_id: selectedProjectId.value }).catch(() => undefined)
}

function openItemDetail(item: ListItem) {
  itemId.value = item.id
  itemDetailOpen.value = true
}

function openCreateModal(status?: ListItemStatus) {
  if (!selectedProjectId.value || itemDetailOpen.value || createProjectModalOpen.value || statusManagerOpen.value) return
  createInitialStatus.value = status
  createModalOpen.value = true
}

async function handleItemCreated(body: Schema['ListItemCreate']) {
  if (await actions.createItem(body).catch(() => undefined)) createModalOpen.value = false
}

function handleProjectSelect(projectId: string | null) {
  selectedProjectId.value = projectId
  mobileProjectsOpen.value = false
}

function openCreateProjectModal() {
  mobileProjectsOpen.value = false
  newProjectName.value = ''
  createProjectModalOpen.value = true
}

async function handleCreateProject() {
  const title = newProjectName.value.trim()
  if (!title || actions.pending.value) return
  const created = await actions.createItem({ title, is_folder: true, parent_id: selectedProjectId.value }).catch(() => undefined)
  if (created) {
    createProjectModalOpen.value = false
    newProjectName.value = ''
  }
}

async function handleRenameProject(project: ListItem) {
  const title = prompt('Enter new project name:', project.title)?.trim()
  if (title && title !== project.title) await actions.updateItem(project.id, { title }).catch(() => undefined)
}

async function handleDeleteProject(project: ListItem) {
  if (confirm(`Move project "${project.title}" and its items to trash?`)) {
    await actions.deleteItem(project.id).catch(() => undefined)
  }
}
</script>
