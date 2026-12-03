import { ref, computed, reactive, watch, onScopeDispose } from 'vue'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useDisks, useFiles } from './queries'
import { useFileMutations } from './mutations'
import { folderTree as buildFolderTree, folderPath } from './folders'
import type { WorkspaceFile } from './types'

export function useFileManager() {
  const { id, role } = useCurrentWorkspace()
  const writable = computed(() => !!role.value && role.value !== 'viewer')
  const { createFolder, uploadFile, renameFile, deleteFile } = useFileMutations()
  const { success, error } = useToast()
  const currentFolderId = ref<string | null>(null)
  const searchQuery = ref('')
  const settledSearch = ref('')
  const previewFile = ref<WorkspaceFile | null>(null)
  const activeDiskId = ref<string | null>(null)
  const fileQuery = useFiles(() => ({
    folder_id: currentFolderId.value ?? undefined,
    search: settledSearch.value || undefined,
    disk_id: activeDiskId.value ?? undefined,
  }))
  const treeQuery = useFiles({ scope: 'workspace', kind: 'folder' })
  const diskQuery = useDisks()
  const files = computed(() => fileQuery.data.value ?? [])
  const filesLoading = fileQuery.isPending
  const filesError = fileQuery.isError
  const treeLoading = treeQuery.isPending
  const sidebarError = computed(() => treeQuery.isError.value || diskQuery.isError.value)
  const folderTree = computed(() => buildFolderTree(treeQuery.data.value ?? []))
  const breadcrumbs = computed(() => folderPath(folderTree.value, currentFolderId.value))
  const previewPath = computed(() => previewFile.value
    ? '/' + [...folderPath(folderTree.value, previewFile.value.folder_id).map(folder => folder.name), previewFile.value.name].join('/')
    : '')
  const disks = computed(() => [...(diskQuery.data.value ?? [])].sort((a, b) =>
    Number(b.is_default) - Number(a.is_default) || a.name.localeCompare(b.name),
  ))

  const switchDisk = (diskId: string | null) => {
    activeDiskId.value = diskId
    currentFolderId.value = null
    historyBack.value = []
    historyForward.value = []
    clearSelection()
    cancelRename()
  }

  // ── View mode (persisted) ───────────────────────────────────
  const viewMode = ref<'grid' | 'list'>(
    (typeof localStorage !== 'undefined' && localStorage.getItem('files-view-mode') as 'grid' | 'list') || 'grid'
  )
  const setViewMode = (mode: 'grid' | 'list') => {
    viewMode.value = mode
    if (typeof localStorage !== 'undefined') localStorage.setItem('files-view-mode', mode)
  }

  // ── Navigation history ──────────────────────────────────────
  const historyBack = ref<(string | null)[]>([])
  const historyForward = ref<(string | null)[]>([])
  const canGoBack = computed(() => historyBack.value.length > 0)
  const canGoForward = computed(() => historyForward.value.length > 0)

  const goBack = () => {
    if (!canGoBack.value) return
    historyForward.value.push(currentFolderId.value)
    currentFolderId.value = historyBack.value.pop()!
    clearSelection()
    cancelRename()
  }

  const goForward = () => {
    if (!canGoForward.value) return
    historyBack.value.push(currentFolderId.value)
    currentFolderId.value = historyForward.value.pop()!
    clearSelection()
    cancelRename()
  }

  // ── Selection ───────────────────────────────────────────────
  const selectedIds = reactive(new Set<string>())
  const lastClickedId = ref<string | null>(null)

  const selectFile = (file: WorkspaceFile, event: MouseEvent) => {
    if (event.metaKey || event.ctrlKey) {
      if (selectedIds.has(file.id)) {
        selectedIds.delete(file.id)
      } else {
        selectedIds.add(file.id)
      }
    } else if (event.shiftKey && lastClickedId.value) {
      const allIds = sortedFiles.value.map(f => f.id)
      const start = allIds.indexOf(lastClickedId.value)
      const end = allIds.indexOf(file.id)
      if (start !== -1 && end !== -1) {
        const [from, to] = start < end ? [start, end] : [end, start]
        selectedIds.clear()
        for (let i = from; i <= to; i++) {
          selectedIds.add(allIds[i])
        }
      }
    } else {
      selectedIds.clear()
      selectedIds.add(file.id)
    }
    lastClickedId.value = file.id
  }

  const clearSelection = () => {
    selectedIds.clear()
    lastClickedId.value = null
  }

  const selectAll = () => {
    sortedFiles.value.forEach(f => selectedIds.add(f.id))
  }

  // ── Sorting ─────────────────────────────────────────────────
  type SortField = 'name' | 'updatedAt' | 'size' | 'mimeType'
  const sortField = ref<SortField>('name')
  const sortDirection = ref<'asc' | 'desc'>('asc')

  const sortedFiles = computed(() => {
    return [...files.value].sort((a, b) => {
      if (a.kind === 'folder' && b.kind === 'file') return -1
      if (a.kind === 'file' && b.kind === 'folder') return 1

      let cmp = 0
      switch (sortField.value) {
        case 'name':
          cmp = a.name.localeCompare(b.name, undefined, { sensitivity: 'base' })
          break
        case 'updatedAt':
          cmp = (a.updated_at ?? '').localeCompare(b.updated_at ?? '')
          break
        case 'size':
          cmp = (a.size_bytes || 0) - (b.size_bytes || 0)
          break
        case 'mimeType':
          cmp = (a.mime_type || '').localeCompare(b.mime_type || '')
          break
      }
      return sortDirection.value === 'asc' ? cmp : -cmp
    })
  })

  const toggleSort = (field: SortField) => {
    if (sortField.value === field) {
      sortDirection.value = sortDirection.value === 'asc' ? 'desc' : 'asc'
    } else {
      sortField.value = field
      sortDirection.value = 'asc'
    }
  }

  // ── Inline rename ───────────────────────────────────────────
  const renamingId = ref<string | null>(null)
  const renameValue = ref('')

  const startRename = (file: WorkspaceFile) => {
    renamingId.value = file.id
    renameValue.value = file.name
  }

  const commitRename = async () => {
    if (renameFile.isPending.value) return
    if (!renamingId.value || !renameValue.value.trim()) {
      cancelRename()
      return
    }
    const originalFile = files.value.find(f => f.id === renamingId.value)
    if (!originalFile || renameValue.value.trim() === originalFile.name) {
      cancelRename()
      return
    }
    try {
      await renameFile.mutateAsync({ file: renamingId.value, name: renameValue.value.trim() })
      success('Renamed')
      cancelRename()
    } catch {
      error('Failed to rename')
    }
  }

  const cancelRename = () => {
    renamingId.value = null
    renameValue.value = ''
  }

  // ── Delete confirmation ─────────────────────────────────────
  const showDeleteDialog = ref(false)
  const fileToDelete = ref<WorkspaceFile | null>(null)

  const confirmDelete = (file: WorkspaceFile) => {
    fileToDelete.value = file
    showDeleteDialog.value = true
  }

  const executeDelete = async () => {
    const file = fileToDelete.value
    if (!file || deleteFile.isPending.value) return
    try {
      const { data } = await deleteFile.mutateAsync(file.id)
      if (data) return
      if (previewFile.value?.id === file.id) previewFile.value = null
      selectedIds.delete(file.id)
      success('Moved to trash')
    } catch (failure) {
      error('Could not move to trash', failure instanceof Error ? failure.message : undefined)
    } finally {
      showDeleteDialog.value = false
      fileToDelete.value = null
    }
  }

  // ── New folder ──────────────────────────────────────────────
  const showNewFolderInput = ref(false)
  const newFolderName = ref('')

  const handleCreateFolder = async () => {
    if (!newFolderName.value.trim() || createFolder.isPending.value) return
    try {
      await createFolder.mutateAsync({ name: newFolderName.value.trim(), folder_id: currentFolderId.value, disk_id: activeDiskId.value })
      newFolderName.value = ''
      showNewFolderInput.value = false
      success('Folder created')
    } catch {
      error('Failed to create folder')
    }
  }

  const navigateToFolder = (folderId: string | null) => {
    if (folderId === currentFolderId.value) return
    historyBack.value.push(currentFolderId.value)
    historyForward.value = []
    currentFolderId.value = folderId
    clearSelection()
    cancelRename()
  }

  const openFile = (file: WorkspaceFile) => {
    if (file.kind === 'folder') {
      navigateToFolder(file.id)
    } else {
      previewFile.value = file
    }
  }

  // ── Upload ──────────────────────────────────────────────────
  const handleUpload = async (fileList: File[], uploadZoneRef?: { addUpload: (name: string) => void; removeUpload: (name: string) => void }) => {
    const workspace = id.value
    const folder_id = currentFolderId.value ?? undefined
    const disk_id = activeDiskId.value ?? undefined
    for (const file of fileList) {
      if (workspace !== id.value || !writable.value) break
      uploadZoneRef?.addUpload(file.name)
      try {
        await uploadFile.mutateAsync({ file, folder_id, disk_id })
        success('File uploaded')
      } catch {
        error(`Failed to upload ${file.name}`)
      } finally {
        uploadZoneRef?.removeUpload(file.name)
      }
    }
  }

  // ── Download ────────────────────────────────────────────────
  const downloadFile = (file: WorkspaceFile) => {
    if (file.download_url) {
      const a = document.createElement('a')
      a.href = file.download_url
      a.download = file.name
      a.click()
    }
  }

  // ── Search ──────────────────────────────────────────────────
  let searchTimeout: ReturnType<typeof setTimeout>
  const debouncedSearch = () => {
    clearTimeout(searchTimeout)
    searchTimeout = setTimeout(() => { settledSearch.value = searchQuery.value.trim() }, 300)
  }

  watch(id, () => {
    switchDisk(null)
    searchQuery.value = ''
    settledSearch.value = ''
    previewFile.value = null
    showDeleteDialog.value = false
    fileToDelete.value = null
    showNewFolderInput.value = false
    newFolderName.value = ''
    clearTimeout(searchTimeout)
  })

  onScopeDispose(() => clearTimeout(searchTimeout))

  // ── Helpers ─────────────────────────────────────────────────
  const getKindLabel = (file: WorkspaceFile): string => {
    if (file.kind === 'folder') return 'Folder'
    const mime = file.mime_type || ''
    if (mime === 'image/jpeg') return 'JPEG Image'
    if (mime === 'image/png') return 'PNG Image'
    if (mime === 'image/gif') return 'GIF Image'
    if (mime === 'image/svg+xml') return 'SVG Image'
    if (mime.startsWith('image/')) return 'Image'
    if (mime === 'application/pdf') return 'PDF Document'
    if (mime.startsWith('video/')) return 'Video'
    if (mime.startsWith('audio/')) return 'Audio'
    if (mime.includes('spreadsheet') || mime.includes('excel') || mime === 'text/csv') return 'Spreadsheet'
    if (mime.includes('document') || mime.includes('word')) return 'Document'
    if (mime.includes('presentation') || mime.includes('powerpoint')) return 'Presentation'
    if (mime.includes('zip') || mime.includes('archive') || mime.includes('tar') || mime.includes('gzip')) return 'Archive'
    if (mime === 'application/json') return 'JSON'
    if (mime.startsWith('text/')) return 'Text'
    return 'File'
  }

  const formatSize = (bytes: number): string => {
    if (bytes < 1024) return `${bytes} B`
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`
  }

  const formatRelative = (date: string | null): string => {
    if (!date) return '—'
    const d = new Date(date)
    const now = new Date()
    const diff = now.getTime() - d.getTime()
    const mins = Math.floor(diff / 60000)
    if (mins < 60) return `${mins}m ago`
    const hrs = Math.floor(mins / 60)
    if (hrs < 24) return `${hrs}h ago`
    const days = Math.floor(hrs / 24)
    if (days < 30) return `${days}d ago`
    return d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
  }

  const itemCountLabel = computed(() => {
    const count = sortedFiles.value.length
    if (count === 0) return 'Empty folder'
    return `${count} item${count !== 1 ? 's' : ''}`
  })

  // ── Context menu items ──────────────────────────────────────
  const getContextMenuItems = (file: WorkspaceFile) => {
    const items: ({ label: string; icon: string; shortcut?: string; color?: 'error'; click: () => void } |
      { label: string; icon: string; shortcut?: string; color?: 'error'; click: () => void }[])[] = []

    if (file.kind === 'folder') {
      items.push({ label: 'Open', icon: 'ph:folder-open', click: () => openFile(file) })
    } else {
      items.push({ label: 'Quick Look', icon: 'ph:eye', shortcut: 'Space', click: () => { previewFile.value = file } })
    }

    items.push([
      ...(file.kind === 'file' && file.download_url
        ? [{ label: 'Download', icon: 'ph:download-simple', click: () => downloadFile(file) }]
        : []),
      ...(writable.value ? [{ label: 'Rename', icon: 'ph:pencil-simple', shortcut: '↵', click: () => startRename(file) }] : []),
    ])

    if (writable.value) items.push([
      { label: 'Delete', icon: 'ph:trash', color: 'error' as const, shortcut: '⌫', click: () => confirmDelete(file) },
    ])

    return items
  }

  return {
    // Core state
    workspaceId: id,
    currentFolderId,
    files,
    filesLoading,
    filesError,
    retryFiles: fileQuery.refetch,
    refreshRestoredFiles: () => Promise.all([fileQuery.refetch(), treeQuery.refetch()]),
    sidebarError,
    writable,
    previewPath,
    folderTree,
    treeLoading,
    searchQuery,
    previewFile,

    // Disks
    disks,
    activeDiskId,
    switchDisk,

    // View mode
    viewMode,
    setViewMode,

    // Navigation
    historyBack,
    historyForward,
    canGoBack,
    canGoForward,
    goBack,
    goForward,
    navigateToFolder,
    openFile,
    breadcrumbs,

    // Selection
    selectedIds,
    selectFile,
    clearSelection,
    selectAll,

    // Sorting
    sortField,
    sortDirection,
    sortedFiles,
    toggleSort,

    // Inline rename
    renamingId,
    renameValue,
    startRename,
    commitRename,
    cancelRename,

    // Delete
    showDeleteDialog,
    deleting: deleteFile.isPending,
    fileToDelete,
    confirmDelete,
    executeDelete,

    // New folder
    showNewFolderInput,
    creatingFolder: createFolder.isPending,
    newFolderName,
    handleCreateFolder,

    // Operations
    handleUpload,
    downloadFile,
    debouncedSearch,

    // Helpers
    getKindLabel,
    formatSize,
    formatRelative,
    itemCountLabel,
    getContextMenuItems,
  }
}
