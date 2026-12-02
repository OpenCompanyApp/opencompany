<template>
  <div class="h-full flex flex-col md:flex-row">
    <!-- Mobile Toolbar -->
    <div class="md:hidden flex items-center gap-2 p-3 border-b border-neutral-200 dark:border-neutral-700 bg-white dark:bg-neutral-900 shrink-0">
      <button
        class="flex items-center gap-2 px-3 py-1.5 rounded-lg bg-neutral-100 dark:bg-neutral-800 text-sm text-neutral-700 dark:text-neutral-200"
        @click="showMobileDocList = true"
      >
        <Icon name="ph:list" class="w-4 h-4" />
        Docs
      </button>
      <span class="flex-1 text-sm font-medium text-neutral-900 dark:text-white truncate">
        {{ selectedDoc?.title || 'Select a document' }}
      </span>
      <button
        v-if="selectedDoc"
        type="button"
        class="p-2 rounded-lg hover:bg-neutral-100 dark:hover:bg-neutral-800 text-neutral-500 dark:text-neutral-400 relative"
        aria-label="Attachments"
        @click="showAttachmentsSidebar = true"
      >
        <Icon name="ph:paperclip" class="w-5 h-5" />
        <span v-if="attachmentCount > 0" class="absolute -top-1 -right-1 w-4 h-4 rounded-full bg-neutral-900 text-white text-[10px] flex items-center justify-center">
          {{ attachmentCount }}
        </span>
      </button>
      <button
        v-if="selectedDoc"
        type="button"
        class="p-2 rounded-lg hover:bg-neutral-100 dark:hover:bg-neutral-800 text-neutral-500 dark:text-neutral-400 relative"
        aria-label="Comments"
        @click="showCommentsSidebar = true"
      >
        <Icon name="ph:chat-circle" class="w-5 h-5" />
        <span v-if="commentCount > 0" class="absolute -top-1 -right-1 w-4 h-4 rounded-full bg-neutral-900 text-white text-[10px] flex items-center justify-center">
          {{ commentCount }}
        </span>
      </button>
    </div>

    <!-- Document List Sidebar - Desktop always visible, Mobile as overlay -->
    <aside
      aria-label="Document list"
      :class="[
        'border-r border-neutral-200 dark:border-neutral-700 flex flex-col shrink-0 bg-white dark:bg-neutral-900',
        'fixed inset-0 top-14 z-30 md:relative md:top-auto md:w-56',
        showMobileDocList ? 'flex' : 'hidden md:flex'
      ]"
    >
      <!-- Mobile close button -->
      <button
        class="md:hidden absolute top-3 right-3 p-2 rounded-lg hover:bg-neutral-100 dark:hover:bg-neutral-800 z-10"
        aria-label="Close document list"
        @click="showMobileDocList = false"
      >
        <Icon name="ph:x" class="w-5 h-5 text-neutral-500 dark:text-neutral-300" />
      </button>
      <DocsDocList
        :documents="documents"
        :workspace-id="workspaceId"
        :read-only="readOnly"
        :loading="list.isPending.value"
        :error="list.isError.value"
        @retry="list.refetch()"
        :selected-id="selectedId"
        title="Documents"
        @select="handleSelectDocumentMobile"
        @create="handleCreateDocument"
        @create-folder="handleCreateFolder"
        @delete="handleDeleteDocument"
        @rename="handleRenameDocument"
        @rename-submit="handleInlineRename"
        @create-child="handleCreateChildDocument"
        @drop="handleDrop"
      />
    </aside>

    <!-- Document Viewer -->
    <DocsDocViewer
      :document="selectedDoc"
      :comments="comments"
      :loading="!!selectedId && detail.isPending.value"
      :error="detail.isError.value"
      :missing="documentMissing"
      :read-only="readOnly || !!selectedDoc?.isSystem"
      :save-status="saveStatus"
      class="flex-1"
      @retry="detail.refetch()"
      @content-change="handleAutoSave"
      @update:title="handleUpdateTitle"
      @delete="selectedDoc && handleDeleteDocument(selectedDoc)"
      @toggle-comments="showCommentsSidebar = !showCommentsSidebar"
      @update:color="handleUpdateColor"
      @update:icon="handleUpdateIcon"
      @reset-appearance="handleResetAppearance"
      @version-history="showVersionHistory = true"
    />

    <!-- Version History Panel -->
    <Transition name="slide-left">
      <aside v-if="showVersionHistory" class="fixed inset-0 top-14 z-30 md:relative md:inset-auto w-full md:w-80 bg-white dark:bg-neutral-900 md:border-l border-neutral-200 dark:border-neutral-700 flex flex-col shrink-0">
        <div class="p-4 border-b border-neutral-200 dark:border-neutral-700">
          <div class="flex items-center justify-between">
            <h3 class="font-semibold text-neutral-900 dark:text-white">Version History</h3>
            <button
              class="p-1.5 rounded-lg hover:bg-neutral-50 dark:hover:bg-neutral-800 text-neutral-500 dark:text-neutral-300 transition-colors"
              aria-label="Close version history"
              @click="showVersionHistory = false"
            >
              <Icon name="ph:x" class="w-4 h-4" />
            </button>
          </div>
        </div>

        <!-- Compare Button -->
        <div v-if="versions.length > 0" class="p-3 border-b border-neutral-200 dark:border-neutral-700">
          <button
            class="w-full px-3 py-2 text-sm bg-neutral-900 text-white rounded-lg hover:bg-neutral-800 transition-colors flex items-center justify-center gap-2"
            @click="handleCompareVersion()"
          >
            <Icon name="ph:git-diff" class="w-4 h-4" />
            Compare Versions
          </button>
        </div>

        <div class="flex-1 overflow-y-auto p-3 space-y-2">
          <div
            v-for="version in versions"
            :key="version.id"
            class="p-3 rounded-lg bg-neutral-50 dark:bg-neutral-800 hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors border border-neutral-200 dark:border-neutral-700"
          >
            <div class="flex items-center justify-between mb-2">
              <span class="text-sm font-medium text-neutral-700 dark:text-neutral-200">
                Version {{ version.version_number }}
              </span>
              <span class="text-xs text-neutral-500 dark:text-neutral-300">
                {{ formatDate(version.created_at) }}
              </span>
            </div>
            <div v-if="version.author" class="flex items-center gap-2 mb-2">
              <AgentAvatar :user="displayAuthor(version.author)" size="xs" />
              <span class="text-xs text-neutral-500 dark:text-neutral-300">{{ version.author.name }}</span>
            </div>
            <p v-if="version.change_description" class="text-xs text-neutral-500 dark:text-neutral-300 line-clamp-2 mb-2">
              {{ version.change_description }}
            </p>
            <div class="flex items-center gap-2">
              <button
                class="text-xs text-neutral-500 dark:text-neutral-300 hover:text-neutral-700 dark:hover:text-neutral-200 transition-colors"
                @click="handleCompareVersion(version)"
              >
                Compare
              </button>
              <span class="text-neutral-300 dark:text-neutral-600">|</span>
              <button
                class="text-xs text-neutral-500 dark:text-neutral-300 hover:text-neutral-700 dark:hover:text-neutral-200 transition-colors"
                :disabled="readOnly || selectedDoc?.isSystem"
                @click="handleRestoreVersion(version)"
              >
                Restore
              </button>
            </div>
          </div>

          <div v-if="versionsQuery.isError.value" class="text-center py-8 text-red-600 dark:text-red-400 text-sm" role="alert">
            Could not load version history. <button class="underline" @click="versionsQuery.refetch()">Retry</button>
          </div>
          <div v-else-if="versionsQuery.isPending.value" class="text-center py-8 text-neutral-500 dark:text-neutral-300 text-sm">
            Loading version history…
          </div>
          <div v-else-if="versions.length === 0" class="text-center py-8 text-neutral-500 dark:text-neutral-300 text-sm">
            No version history yet
          </div>
        </div>
      </aside>
    </Transition>

    <!-- Diff Viewer Modal -->
    <DocsDocumentDiffViewer
      v-if="selectedDoc"
      :open="showDiffViewer"
      :versions="versions"
      :current-document="selectedDoc"
      :initial-version-id="comparedVersion"
      :read-only="readOnly || selectedDoc.isSystem"
      @update:open="showDiffViewer = $event"
      @restore="handleRestoreFromDiff"
    />

    <!-- Attachments Sidebar -->
    <Transition name="slide-left">
      <aside v-if="showAttachmentsSidebar && selectedDoc && workspaceId" class="fixed inset-0 top-14 z-30 md:relative md:inset-auto w-full md:w-80 bg-white dark:bg-neutral-900 md:border-l border-neutral-200 dark:border-neutral-700 flex flex-col shrink-0">
        <DocsDocumentAttachments
          :workspace-id="workspaceId"
          :document-id="selectedDoc.id"
          :read-only="readOnly || selectedDoc.isSystem"
          @close="showAttachmentsSidebar = false"
        />
      </aside>
    </Transition>

    <!-- Comment Sidebar -->
    <Transition name="slide-left">
      <aside v-if="showCommentsSidebar" class="fixed inset-0 top-14 z-30 md:relative md:inset-auto w-full md:w-80 bg-white dark:bg-neutral-900 md:border-l border-neutral-200 dark:border-neutral-700 flex flex-col shrink-0">
        <div class="p-4 border-b border-neutral-200 dark:border-neutral-700">
          <div class="flex items-center justify-between">
            <h3 class="font-semibold text-neutral-900 dark:text-white">
              Comments
              <span class="ml-1 text-sm text-neutral-500 dark:text-neutral-300">({{ commentCount }})</span>
            </h3>
            <button
              class="p-1.5 rounded-lg hover:bg-neutral-50 dark:hover:bg-neutral-800 text-neutral-500 dark:text-neutral-300 transition-colors"
              aria-label="Close comments"
              @click="showCommentsSidebar = false"
            >
              <Icon name="ph:x" class="w-4 h-4" />
            </button>
          </div>
        </div>

        <!-- Add Comment Form -->
        <div v-if="!readOnly && selectedDoc" class="p-4 border-b border-neutral-200 dark:border-neutral-700">
          <textarea
            v-model="newCommentContent"
            placeholder="Add a comment..."
            class="w-full bg-neutral-50 dark:bg-neutral-800 rounded-lg p-3 text-sm resize-none outline-none border border-neutral-200 dark:border-neutral-700 focus:border-neutral-300 dark:text-white dark:placeholder:text-neutral-400"
            rows="3"
          />
          <button
            class="mt-2 w-full px-3 py-2 text-sm rounded-lg font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 disabled:opacity-50"
            :disabled="!newCommentContent.trim() || commentsApi.create.isPending.value"
            @click="handleAddComment"
          >
            Add Comment
          </button>
        </div>

        <!-- Comments List -->
        <div class="flex-1 overflow-y-auto p-3 space-y-3">
          <DocsCommentThread
            v-for="comment in comments"
            :key="comment.id"
            :comment="comment"
            :read-only="readOnly"
            @reply="handleReplyToComment"
            @resolve="handleResolveComment"
            @delete="handleDeleteComment"
          />

          <div v-if="commentsQuery.isError.value" class="text-center py-8 text-red-600 dark:text-red-400 text-sm" role="alert">
            Could not load comments. <button class="underline" @click="commentsQuery.refetch()">Retry</button>
          </div>
          <div v-else-if="commentsQuery.isPending.value && selectedId" class="text-center py-8 text-neutral-500 dark:text-neutral-300 text-sm">
            Loading comments…
          </div>
          <div v-else-if="commentCount === 0" class="text-center py-8 text-neutral-500 dark:text-neutral-300 text-sm">
            No comments yet
          </div>
        </div>
      </aside>
    </Transition>

    <!-- Floating Actions (desktop only, mobile uses toolbar) -->
    <div class="hidden md:flex fixed bottom-6 right-6 items-center gap-2">
      <button
        v-if="selectedDoc"
        class="p-3 rounded-full bg-neutral-100 dark:bg-neutral-700 shadow-lg border border-neutral-200 dark:border-neutral-600 hover:bg-neutral-50 dark:hover:bg-neutral-600 transition-colors relative"
        title="Attachments"
        @click="showAttachmentsSidebar = !showAttachmentsSidebar"
      >
        <Icon name="ph:paperclip" class="w-5 h-5 text-neutral-700 dark:text-neutral-200" />
        <span v-if="attachmentCount > 0" class="absolute -top-1 -right-1 w-5 h-5 rounded-full bg-neutral-900 text-white text-xs flex items-center justify-center">
          {{ attachmentCount }}
        </span>
      </button>
      <button
        v-if="selectedDoc"
        class="p-3 rounded-full bg-neutral-100 dark:bg-neutral-700 shadow-lg border border-neutral-200 dark:border-neutral-600 hover:bg-neutral-50 dark:hover:bg-neutral-600 transition-colors relative"
        title="Comments"
        @click="showCommentsSidebar = !showCommentsSidebar"
      >
        <Icon name="ph:chat-circle" class="w-5 h-5 text-neutral-700 dark:text-neutral-200" />
        <span v-if="commentCount > 0" class="absolute -top-1 -right-1 w-5 h-5 rounded-full bg-neutral-900 text-white text-xs flex items-center justify-center">
          {{ commentCount }}
        </span>
      </button>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import { isUnavailableResource } from '@/api/errors'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import DocsDocList from './components/DocList.vue'
import DocsDocViewer from './components/DocViewer.vue'
import DocsDocumentDiffViewer from './components/DocumentDiffViewer.vue'
import DocsDocumentAttachments from './components/DocumentAttachments.vue'
import DocsCommentThread from './components/CommentThread.vue'
import { useCommentMutations, useDocumentMutations, type DocumentTarget } from './mutations'
import { useDocument, useDocumentAttachments, useDocumentComments, useDocuments, useDocumentVersions } from './queries'
import { displayAuthor, toCommentThreads, toDocumentItem, type DocumentItem, type DocumentPatch, type DocumentVersion } from './types'
import { isDocumentConflict, useDocumentAutosave } from './useDocumentAutosave'

const { id: workspaceId, role } = useCurrentWorkspace()
const readOnly = computed(() => role.value === 'viewer')
const toast = useToast()
const route = useRoute()
const router = useRouter()
const documentsApi = useDocumentMutations()
const commentsApi = useCommentMutations()

const showVersionHistory = ref(false)
const showCommentsSidebar = ref(false)
const showMobileDocList = ref(false)
const showAttachmentsSidebar = ref(false)
const showDiffViewer = ref(false)
const comparedVersion = ref<string>()
const newCommentContent = ref('')
const list = useDocuments(workspaceId)
const documents = computed(() => (list.data.value ?? []).map(toDocumentItem)
  .sort((a, b) => (b.updatedAt ?? '').localeCompare(a.updatedAt ?? '') || a.id.localeCompare(b.id)))
const defaultDocument = ref<string>()
watch(workspaceId, () => { defaultDocument.value = undefined }, { flush: 'sync' })
watch(documents, rows => {
  if (!rows.some(doc => doc.id === defaultDocument.value)) {
    defaultDocument.value = (rows.find(doc => !doc.isFolder) ?? rows[0])?.id
  }
}, { immediate: true })
// A linked document can be resolved before the tree loads and even while its
// search filter hides that document. Only the bare Docs route uses the default.
const selectedId = computed(() => typeof route.query.document === 'string' && route.query.document
  ? route.query.document : defaultDocument.value)
const detail = useDocument(workspaceId, selectedId)
const documentMissing = computed(() => isUnavailableResource(detail.error.value))
const commentsQuery = useDocumentComments(workspaceId, selectedId)
const versionsQuery = useDocumentVersions(workspaceId, selectedId)
const attachmentsQuery = useDocumentAttachments(workspaceId, selectedId)

const comments = computed(() => toCommentThreads(commentsQuery.data.value ?? []))
const commentCount = computed(() => commentsQuery.data.value?.length ?? 0)
const versions = computed(() => versionsQuery.data.value ?? [])
const attachmentCount = computed(() => attachmentsQuery.data.value?.length ?? 0)

const autosave = useDocumentAutosave(({ workspace, document, html, baseVersion }) =>
  documentsApi.update.mutateAsync({ workspace, document, baseVersion, body: { content: html, content_format: 'html' } }))
const selectedTarget = computed(() => targetFor(selectedId.value))
const draft = computed(() => selectedTarget.value ? autosave.draft(selectedTarget.value) : undefined)
const selectedDoc = computed(() => {
  const record = detail.data.value
  if (!record) return null
  const document = toDocumentItem(record)
  return draft.value?.html != null ? { ...document, content: draft.value.html, contentFormat: 'html' as const } : document
})
const saveStatus = computed(() => draft.value?.status ?? 'idle')

watch(selectedId, () => {
  newCommentContent.value = ''
  showDiffViewer.value = false
})

onBeforeRouteLeave(async () => { await autosave.flushAll() })
onBeforeRouteUpdate(async (to, from) => {
  if (to.params.ws !== from.params.ws || to.query.document !== from.query.document) await autosave.flushAll()
})

function targetFor(document = selectedId.value): DocumentTarget | undefined {
  return workspaceId.value && document ? { workspace: workspaceId.value, document } : undefined
}

function notifyFailure(title: string, error: unknown) {
  toast.error(title, error instanceof Error ? error.message : undefined)
}

function handleSelectDocumentMobile(doc: DocumentItem) {
  void router.push({ query: { ...route.query, document: doc.id } })
  showMobileDocList.value = false
}

const currentFolderId = computed(() => selectedDoc.value?.isFolder ? selectedDoc.value.id : selectedDoc.value?.parentId)

async function createDocument(folder: boolean, parentId = currentFolderId.value) {
  const workspace = workspaceId.value
  if (!workspace || readOnly.value) return
  try {
    const created = await documentsApi.create.mutateAsync({
      workspace,
      body: { title: folder ? 'New Folder' : 'Untitled Document', is_folder: folder, parent_id: parentId },
    })
    if (!folder && workspaceId.value === workspace) handleSelectDocumentMobile(toDocumentItem(created))
  } catch (error) {
    notifyFailure(folder ? 'Could not create folder' : 'Could not create document', error)
  }
}

const handleCreateDocument = () => createDocument(false)
const handleCreateFolder = () => createDocument(true)
const handleCreateChildDocument = (folder: DocumentItem) => createDocument(false, folder.id)

// The shell's New Document command and the legacy shortcut use this query.
watch(() => [workspaceId.value, route.query.action] as const, async ([workspace, action]) => {
  if (!workspace || action !== 'new') return
  const { action: _, ...query } = route.query
  await router.replace({ query })
  if (workspaceId.value === workspace) await handleCreateDocument()
}, { immediate: true })

async function handleDeleteDocument(doc: DocumentItem) {
  const target = targetFor(doc.id)
  if (!target || !confirm(doc.isFolder
    ? `Delete folder "${doc.title}" and all its contents?`
    : `Delete "${doc.title}"?`)) return

  try {
    await documentsApi.trash.mutateAsync(target)
    autosave.discard(target)
    if (workspaceId.value === target.workspace && !documents.value.some(item => item.id === selectedId.value)) {
      await router.replace({ query: { ...route.query, document: defaultDocument.value } })
    }
  } catch (error) {
    notifyFailure('Could not delete document', error)
  }
}

async function patchDocument(target: DocumentTarget | undefined, body: DocumentPatch, errorTitle: string) {
  if (!target) return
  try {
    await documentsApi.update.mutateAsync({ ...target, body })
  } catch (error) {
    notifyFailure(errorTitle, error)
  }
}

function handleRenameDocument(doc: DocumentItem) {
  const title = prompt('Rename:', doc.title)?.trim()
  if (title && title !== doc.title) void handleInlineRename({ item: doc, title })
}

const handleInlineRename = ({ item, title }: { item: DocumentItem; title: string }) =>
  patchDocument(targetFor(item.id), { title }, 'Could not rename document')

function handleDrop({ item, target, position }: { item: DocumentItem; target: DocumentItem; position: string | null }) {
  const parent_id = position === 'inside' && target.isFolder ? target.id : target.parentId
  return patchDocument(targetFor(item.id), { parent_id }, 'Could not move document')
}

function handleAutoSave(html: string) {
  const target = selectedTarget.value
  const record = detail.data.value
  if (target && record?.id === target.document) autosave.edit(target, record.version, html)
}

const handleUpdateColor = (color: string | null) => patchDocument(selectedTarget.value, { color }, 'Could not update color')
const handleUpdateIcon = (icon: string | null) => patchDocument(selectedTarget.value, { icon }, 'Could not update icon')
const handleUpdateTitle = (title: string) => patchDocument(selectedTarget.value, { title }, 'Could not rename document')
const handleResetAppearance = () => patchDocument(selectedTarget.value, { color: null, icon: null }, 'Could not reset document appearance')

async function handleRestoreVersion(version: DocumentVersion) {
  const target = selectedTarget.value
  if (!target || !confirm(`Restore to version ${version.version_number}? This will create a snapshot of the current state.`)) return

  await autosave.flush(target)
  const record = detail.data.value
  if (record?.id !== target.document || selectedTarget.value?.workspace !== target.workspace) return
  if (autosave.draft(target)?.html != null) {
    toast.error('The current draft could not be saved', 'Copy your changes before reloading the document.')
    return
  }
  try {
    await documentsApi.restoreVersion.mutateAsync({ ...target, version: version.id, baseVersion: record.version })
    showDiffViewer.value = false
  } catch (error) {
    notifyFailure('Could not restore version', error)
    if (isDocumentConflict(error)) void detail.refetch()
  }
}

function handleCompareVersion(version?: DocumentVersion) {
  comparedVersion.value = version?.id
  showDiffViewer.value = true
}

function handleRestoreFromDiff(id: string) {
  const version = versions.value.find(item => item.id === id)
  if (version) void handleRestoreVersion(version)
}

async function handleAddComment() {
  const target = selectedTarget.value
  const content = newCommentContent.value.trim()
  if (!target || !content) return
  try {
    await commentsApi.create.mutateAsync({ ...target, content })
    if (selectedId.value === target.document) newCommentContent.value = ''
  } catch (error) {
    notifyFailure('Could not add comment', error)
  }
}

async function handleReplyToComment(parent_id: string, content: string) {
  const target = selectedTarget.value
  if (!target) return
  try {
    await commentsApi.create.mutateAsync({ ...target, parent_id, content })
  } catch (error) {
    notifyFailure('Could not reply to comment', error)
  }
}

async function handleResolveComment(comment: string, resolved: boolean) {
  const target = selectedTarget.value
  if (!target) return
  try {
    await commentsApi.resolve.mutateAsync({ ...target, comment, resolved })
  } catch (error) {
    notifyFailure('Could not update comment', error)
  }
}

async function handleDeleteComment(comment: string) {
  const target = selectedTarget.value
  if (!target || !confirm('Delete this comment?')) return
  try {
    await commentsApi.remove.mutateAsync({ ...target, comment })
  } catch (error) {
    notifyFailure('Could not delete comment', error)
  }
}

function formatDate(date: string | null) {
  return date ? new Date(date).toLocaleDateString('en-US', {
    month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit',
  }) : ''
}
</script>

<style scoped>
.slide-left-enter-active,
.slide-left-leave-active {
  transition: all 0.3s ease;
}

.slide-left-enter-from,
.slide-left-leave-to {
  opacity: 0;
  transform: translateX(20px);
}
</style>
