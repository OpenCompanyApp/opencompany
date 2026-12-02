<template>
  <div class="flex flex-col h-full bg-white dark:bg-neutral-900">
    <!-- Header -->
    <div class="p-3 border-b border-neutral-200 dark:border-neutral-700">
      <!-- Title Row -->
      <div class="flex items-center justify-between mb-3 pr-10 md:pr-0">
        <div>
          <h2 class="text-sm font-semibold text-neutral-900 dark:text-white">{{ title }}</h2>
          <p v-if="!loading" class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">
            {{ documentCount }} {{ documentCount === 1 ? 'document' : 'documents' }}
            <span v-if="folderCount > 0" class="text-neutral-400 dark:text-neutral-500">
              · {{ folderCount }} {{ folderCount === 1 ? 'folder' : 'folders' }}
            </span>
          </p>
        </div>

        <!-- Actions -->
        <div class="flex items-center gap-1">
          <DropdownMenu v-if="!readOnly" :items="createDropdownItems">
            <button
              type="button"
              aria-label="Create document or folder"
              class="p-1.5 rounded-lg bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
            >
              <Icon name="ph:plus" class="w-4 h-4" />
            </button>
          </DropdownMenu>
        </div>
      </div>

      <!-- Search -->
      <div class="relative">
        <Icon
          name="ph:magnifying-glass"
          class="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-neutral-400 dark:text-neutral-500 pointer-events-none"
        />
        <input
          v-model="searchQuery"
          type="text"
          placeholder="Search documents..."
          class="w-full pl-9 pr-3 py-2 text-sm bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg outline-none placeholder:text-neutral-400 dark:placeholder:text-neutral-500 text-neutral-900 dark:text-white focus:border-neutral-300 dark:focus:border-neutral-600 focus:ring-1 focus:ring-neutral-300 dark:focus:ring-neutral-600 transition-all"
        />
        <button
          v-if="searchQuery"
          type="button"
          class="absolute right-2 top-1/2 -translate-y-1/2 p-1 rounded hover:bg-neutral-200 dark:hover:bg-neutral-700 transition-colors"
          aria-label="Clear search"
          @click="searchQuery = ''"
        >
          <Icon name="ph:x" class="w-3 h-3 text-neutral-400" />
        </button>
      </div>
      <p v-if="searching" class="text-[11px] text-neutral-400 dark:text-neutral-500 mt-1.5 flex items-center gap-1">
        <Icon name="ph:circle-notch" class="w-3 h-3 animate-spin" />
        Searching content...
      </p>
      <p v-if="searchFailed" class="text-[11px] text-red-600 dark:text-red-400 mt-1.5" role="alert">
        Could not search content. <button class="underline" @click="search.refetch()">Retry</button>
      </p>
    </div>

    <!-- Tree Content -->
    <div class="flex-1 overflow-y-auto p-1">
      <!-- Loading State -->
      <div v-if="loading" class="space-y-1 p-2">
        <div v-for="i in 5" :key="i" class="flex items-center gap-2 p-2 animate-pulse">
          <div class="w-5 h-5 rounded bg-neutral-200 dark:bg-neutral-700" />
          <div class="flex-1 h-4 rounded bg-neutral-200 dark:bg-neutral-700" />
        </div>
      </div>

      <p v-else-if="error" class="p-3 text-sm text-red-600 dark:text-red-400" role="alert">
        Could not load documents. <button class="underline" @click="emit('retry')">Retry</button>
      </p>

      <!-- Tree View -->
      <template v-else-if="displayedDocuments.length > 0">
        <DocsDocTreeItem
          v-for="doc in rootDocuments"
          :key="doc.id"
          :item="doc"
          :all-items="displayedDocuments"
          :level="0"
          :selected-id="selectedId ?? null"
          :highlight-query="searchQuery"
          :show-actions="!readOnly"
          :show-metadata="false"
          size="sm"
          @select="handleSelect"
          @delete="(doc) => emit('delete', doc)"
          @rename="(doc) => emit('rename', doc)"
          @rename-submit="(payload) => emit('rename-submit', payload)"
          @create-child="(doc) => emit('create-child', doc)"
          @drop="(event) => emit('drop', event)"
          :draggable="!readOnly"
        />
      </template>

      <!-- Search Empty State -->
      <div v-else-if="searchQuery && !searching" class="flex flex-col items-center justify-center py-12 px-4">
        <div class="w-10 h-10 rounded-full bg-neutral-100 dark:bg-neutral-800 flex items-center justify-center mb-3">
          <Icon name="ph:magnifying-glass" class="w-5 h-5 text-neutral-400 dark:text-neutral-500" />
        </div>
        <p class="text-sm font-medium text-neutral-900 dark:text-white mb-1">No results</p>
        <p class="text-xs text-neutral-500 dark:text-neutral-400 text-center">
          No documents match "{{ searchQuery }}"
        </p>
        <button
          type="button"
          class="mt-3 text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white transition-colors"
          @click="searchQuery = ''"
        >
          Clear search
        </button>
      </div>

      <!-- Empty State -->
      <div v-else-if="!searchQuery" class="flex flex-col items-center justify-center py-12 px-4">
        <div class="w-12 h-12 rounded-xl bg-neutral-100 dark:bg-neutral-800 flex items-center justify-center mb-3">
          <Icon name="ph:folder-dashed" class="w-6 h-6 text-neutral-400 dark:text-neutral-500" />
        </div>
        <p class="text-sm font-medium text-neutral-900 dark:text-white mb-1">{{ emptyTitle }}</p>
        <p class="text-xs text-neutral-500 dark:text-neutral-400 text-center mb-4">
          {{ readOnly ? "Documents will appear here when someone creates one" : emptyDescription }}
        </p>
        <button
          type="button"
          v-if="!readOnly"
          class="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
          @click="emit('create')"
        >
          <Icon name="ph:plus" class="w-3.5 h-3.5" />
          Create document
        </button>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { useDocumentSearch } from '../queries'
import { toDocumentItem } from '../types'
import type { DocumentItem as Document } from '@/areas/docs/types'
import Icon from '@/components/shared/Icon.vue'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import DocsDocTreeItem from '@/areas/docs/components/DocTreeItem.vue'

const props = withDefaults(defineProps<{
  documents: Document[]
  selectedId?: string
  workspaceId?: string
  error?: boolean
  readOnly?: boolean
  title?: string
  emptyTitle?: string
  emptyDescription?: string
  loading?: boolean
}>(), {
  title: 'Documents',
  emptyTitle: 'No documents yet',
  emptyDescription: 'Create your first document to get started',
  loading: false,
})

const emit = defineEmits<{
  select: [doc: Document]
  create: []
  createFolder: []
  delete: [doc: Document]
  rename: [doc: Document]
  'rename-submit': [payload: { item: Document; title: string }]
  'create-child': [doc: Document]
  retry: []
  drop: [event: { item: Document; target: Document; position: string | null }]
}>()

const searchQuery = ref('')
const debouncedQuery = ref('')
watch(searchQuery, (query, _, onCleanup) => {
  const timer = setTimeout(() => { debouncedQuery.value = query.trim() }, 300)
  onCleanup(() => clearTimeout(timer))
})
const search = useDocumentSearch(() => props.workspaceId, debouncedQuery)
const searchedCurrentTerm = computed(() => debouncedQuery.value.length >= 2 && debouncedQuery.value === searchQuery.value.trim())
const searchResults = computed(() => searchedCurrentTerm.value ? (search.data.value ?? []).map(toDocumentItem) : [])
const searching = computed(() => searchedCurrentTerm.value && search.isFetching.value)
const searchFailed = computed(() => searchedCurrentTerm.value && search.isError.value)

// Computed
const documentCount = computed(() =>
  props.documents.filter(d => !d.isFolder).length
)

const folderCount = computed(() =>
  props.documents.filter(d => d.isFolder).length
)

const filteredDocuments = computed(() => {
  // Server-side results ready — use them
  if (searchResults.value.length) return searchResults.value

  // Typing but API not back yet — instant title/author filter
  if (searchQuery.value) {
    const q = searchQuery.value.toLowerCase()
    return props.documents.filter(doc =>
      doc.title.toLowerCase().includes(q) ||
      doc.author?.name?.toLowerCase().includes(q)
    )
  }

  // No search — full tree
  return props.documents
})

// Icon map for identity files
const identityFileIcons: Record<string, string> = {
  'IDENTITY.md': 'ph:identification-card-fill',
  'INSTRUCTIONS.md': 'ph:book-open-text-fill',
  'MEMORY.md': 'ph:brain-fill',
}

const displayedDocuments = computed(() => {
  const docs = filteredDocuments.value

  const agentsRoot = docs.find(d => d.isFolder && d.title === 'agents' && !d.parentId)
  if (!agentsRoot) return docs

  // Collect agent name folder IDs (direct children of agents root)
  const agentFolderIds = new Set(
    docs.filter(d => d.parentId === agentsRoot.id && d.isFolder).map(d => d.id)
  )

  // Collect identity folder IDs (children of agent folders named "identity")
  const identityFolderIds = new Set(
    docs.filter(d => agentFolderIds.has(d.parentId!) && d.isFolder && d.title === 'identity').map(d => d.id)
  )

  // Collect ALL IDs in the agents tree (for fallback purple)
  const allAgentIds = new Set<string>()
  const collect = (parentId: string) => {
    if (allAgentIds.has(parentId)) return
    allAgentIds.add(parentId)
    docs.filter(d => d.parentId === parentId).forEach(d => collect(d.id))
  }
  collect(agentsRoot.id)

  return docs.map(d => {
    if (d.color || d.icon || !allAgentIds.has(d.id)) return d

    // agents root folder -> purple
    if (d.id === agentsRoot.id) return { ...d, color: 'purple' }

    // Agent name folders (atlas, echo, etc.) -> blue
    if (agentFolderIds.has(d.id)) return { ...d, color: 'blue' }

    // Identity folders -> orange
    if (identityFolderIds.has(d.id)) return { ...d, color: 'orange' }

    // Files inside identity folders -> orange + specific icon
    if (d.parentId && identityFolderIds.has(d.parentId)) {
      const icon = identityFileIcons[d.title] || null
      return { ...d, color: 'orange', ...(icon && { icon }) }
    }

    // Everything else in agents tree -> purple
    return { ...d, color: 'purple' }
  })
})

const rootDocuments = computed(() => {
  // Search results are flat — show all as top-level items
  if (searchQuery.value.trim()) return displayedDocuments.value
  return displayedDocuments.value.filter(doc => !doc.parentId)
})

// Create dropdown items
const createDropdownItems = computed(() => [
  [
    {
      label: 'New Document',
      icon: 'ph:file-text',
      click: () => emit('create')
    },
    {
      label: 'New Folder',
      icon: 'ph:folder-simple-plus',
      click: () => emit('createFolder')
    },
  ],
])

// Handlers
const handleSelect = (doc: Document) => {
  emit('select', doc)
}
</script>
