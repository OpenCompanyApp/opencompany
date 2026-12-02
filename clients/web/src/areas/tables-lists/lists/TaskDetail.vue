<template>
  <Slideover
    v-model:open="isOpen"
    side="right"
    size="lg"
    :show-close="false"
  >
    <template #header>
      <div class="flex items-start justify-between gap-4 w-full">
        <div class="flex-1 min-w-0">
          <div class="flex items-center gap-2 mb-2">
            <span
              :class="[
                'px-2 py-0.5 text-xs font-medium rounded-full',
                priorityClasses[task.priority]
              ]"
            >
              {{ task.priority }}
            </span>
            <span
              :class="[
                'px-2 py-0.5 text-xs font-medium rounded-full',
                statusClasses[task.status]
              ]"
            >
              {{ statusLabels[task.status] }}
            </span>
          </div>
          <input
            v-if="editing"
            v-model="editedTask.title"
            class="w-full text-xl font-semibold text-neutral-900 dark:text-white bg-transparent border-b border-neutral-200 dark:border-neutral-700 focus:border-neutral-900 dark:focus:border-white outline-none pb-1"
            placeholder="Task title"
          />
          <h2 v-else class="text-xl font-semibold text-neutral-900 dark:text-white truncate">
            {{ task.title }}
          </h2>
        </div>
        <div class="flex items-center gap-2">
          <button
            v-if="!editing"
            class="p-2 text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-white hover:bg-neutral-50 dark:hover:bg-neutral-700 rounded-lg transition-colors"
            @click="startEditing"
          >
            <Icon name="ph:pencil-simple" class="w-5 h-5" />
          </button>
          <button
            class="p-2 text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-white hover:bg-neutral-50 dark:hover:bg-neutral-700 rounded-lg transition-colors"
            @click="isOpen = false"
          >
            <Icon name="ph:x" class="w-5 h-5" />
          </button>
        </div>
      </div>
    </template>

    <template #body>
      <!-- Content -->
      <div class="space-y-6">
            <!-- Description -->
            <div>
              <div class="flex items-center justify-between mb-2">
                <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400">
                  Description
                </label>
                <span v-if="editing" class="text-xs text-neutral-400 dark:text-neutral-500">Markdown supported</span>
              </div>
              <template v-if="editing">
                <div class="border border-neutral-200 dark:border-neutral-700 rounded-lg overflow-hidden">
                  <div class="flex border-b border-neutral-200 dark:border-neutral-700 bg-neutral-50 dark:bg-neutral-800">
                    <button
                      type="button"
                      :class="[
                        'px-3 py-1.5 text-xs font-medium transition-colors',
                        !descriptionPreview
                          ? 'text-neutral-900 dark:text-white border-b-2 border-neutral-900 dark:border-white'
                          : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'
                      ]"
                      @click="descriptionPreview = false"
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      :class="[
                        'px-3 py-1.5 text-xs font-medium transition-colors',
                        descriptionPreview
                          ? 'text-neutral-900 dark:text-white border-b-2 border-neutral-900 dark:border-white'
                          : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'
                      ]"
                      @click="descriptionPreview = true"
                    >
                      Preview
                    </button>
                  </div>
                  <textarea
                    v-if="!descriptionPreview"
                    v-model="editedTask.description"
                    rows="6"
                    class="w-full px-3 py-2 bg-white dark:bg-neutral-900 text-sm text-neutral-700 dark:text-neutral-200 font-mono resize-none focus:outline-none"
                    placeholder="Add a description... (Markdown supported)"
                  />
                  <div
                    v-else
                    class="px-3 py-2 min-h-[9rem] prose prose-sm prose-neutral dark:prose-invert max-w-none"
                    v-html="renderedEditDescription"
                  />
                </div>
              </template>
              <div
                v-else-if="task.description"
                class="prose prose-sm prose-neutral dark:prose-invert max-w-none"
                v-html="renderedViewDescription"
              />
              <p v-else class="text-neutral-500 dark:text-neutral-400 text-sm italic">No description</p>
            </div>

            <!-- Assignee -->
            <div>
              <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400 mb-2">
                Assignee
              </label>
              <div v-if="task.assignee" class="flex items-center gap-3 p-3 bg-neutral-50 dark:bg-neutral-800 rounded-lg">
                <AgentAvatar :user="task.assignee" size="md" />
                <div>
                  <a
                    :href="memberUrl(task.assignee)"
                    class="font-medium text-neutral-900 dark:text-white hover:text-neutral-900 dark:hover:text-white transition-colors"
                  >
                    {{ task.assignee.name }}
                  </a>
                  <p class="text-sm text-neutral-500 dark:text-neutral-400 capitalize">
                    {{ task.assignee.type }}
                  </p>
                </div>
              </div>
              <p v-else class="text-neutral-500 dark:text-neutral-400">Unassigned</p>
            </div>

            <!-- Status & Priority -->
            <div class="grid grid-cols-2 gap-4">
              <div>
                <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400 mb-2">
                  Status
                </label>
                <select
                  v-if="editing"
                  v-model="editedTask.status"
                  class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 dark:focus:border-neutral-600 focus:outline-none"
                >
                  <option v-for="s in sortedStatuses" :key="s.slug" :value="s.slug">{{ s.name }}</option>
                </select>
                <div v-else class="flex items-center gap-2">
                  <span :class="['w-2 h-2 rounded-full', statusDots[task.status]]" />
                  <span class="text-neutral-700 dark:text-neutral-300">{{ statusLabels[task.status] }}</span>
                </div>
              </div>
              <div>
                <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400 mb-2">
                  Priority
                </label>
                <select
                  v-if="editing"
                  v-model="editedTask.priority"
                  class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 dark:focus:border-neutral-600 focus:outline-none"
                >
                  <option value="low">Low</option>
                  <option value="medium">Medium</option>
                  <option value="high">High</option>
                  <option value="urgent">Urgent</option>
                </select>
                <div v-else class="flex items-center gap-2">
                  <span :class="['w-2 h-2 rounded-full', priorityDots[task.priority]]" />
                  <span class="text-neutral-700 dark:text-neutral-300 capitalize">{{ task.priority }}</span>
                </div>
              </div>
            </div>

            <!-- Due Date -->
            <div>
              <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400 mb-2">
                Due Date
              </label>
              <input
                v-if="editing"
                v-model="editedTask.due_date"
                type="date"
                class="w-full px-3 py-2 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 focus:border-neutral-300 dark:focus:border-neutral-600 focus:outline-none"
              />
              <div v-else-if="task.due_date" class="flex items-center gap-2">
                <Icon name="ph:calendar" class="w-4 h-4" :class="dueDateColorClass" />
                <span :class="dueDateColorClass">{{ formatDueDate(task.due_date) }}</span>
              </div>
              <p v-else class="text-neutral-500 dark:text-neutral-400">Not set</p>
            </div>

            <!-- Collaborators -->
            <div v-if="task.collaborators && task.collaborators.length > 0">
              <label class="block text-sm font-medium text-neutral-500 dark:text-neutral-400 mb-2">
                Collaborators
              </label>
              <div class="flex flex-wrap gap-2">
                <div
                  v-for="collab in task.collaborators"
                  :key="collab.id"
                  class="flex items-center gap-2 px-3 py-1.5 bg-neutral-50 dark:bg-neutral-800 rounded-lg"
                >
                  <AgentAvatar :user="collab" size="xs" />
                  <a
                    :href="memberUrl(collab)"
                    class="text-sm text-neutral-700 dark:text-neutral-300 hover:text-neutral-900 dark:hover:text-white transition-colors"
                  >
                    {{ collab.name }}
                  </a>
                </div>
              </div>
            </div>

            <!-- Timestamps -->
            <div class="pt-4 border-t border-neutral-200 dark:border-neutral-700">
              <div class="grid grid-cols-2 gap-4 text-sm">
                <div>
                  <span class="text-neutral-500 dark:text-neutral-400">Created</span>
                  <p class="text-neutral-700 dark:text-neutral-300">
                    {{ formatDate(task.created_at) }}
                  </p>
                </div>
                <div v-if="task.completed_at">
                  <span class="text-neutral-500 dark:text-neutral-400">Completed</span>
                  <p class="text-neutral-700 dark:text-neutral-300">
                    {{ formatDate(task.completed_at) }}
                  </p>
                </div>
              </div>
            </div>

            <!-- Comments -->
            <div class="pt-4 border-t border-neutral-200 dark:border-neutral-700">
              <div class="flex items-center justify-between mb-4">
                <h3 class="text-sm font-medium text-neutral-500 dark:text-neutral-400">
                  Comments ({{ comments.length }})
                </h3>
              </div>

              <!-- Comment List -->
              <div class="space-y-4 mb-4">
                <div v-if="loadingComments" class="flex items-center justify-center py-4">
                  <Icon name="ph:spinner" class="w-5 h-5 text-neutral-500 dark:text-neutral-400 animate-spin" />
                </div>
                <p v-else-if="commentsError" class="text-sm text-neutral-500 dark:text-neutral-400" role="alert">{{ commentsError.message }}</p>
              <div v-else-if="comments.length === 0" class="text-center py-4">
                  <p class="text-sm text-neutral-500 dark:text-neutral-400">No comments yet</p>
                </div>
                <template v-else>
                  <div
                    v-for="comment in comments"
                    :key="comment.id"
                    class="group"
                  >
                    <!-- Top-level comment -->
                    <div class="flex gap-3">
                      <AgentAvatar v-if="comment.author" :user="comment.author" size="sm" />
                      <div class="flex-1 min-w-0">
                        <div class="flex items-center gap-2 mb-1">
                          <a
                            v-if="comment.author"
                            :href="memberUrl(comment.author)"
                            class="text-sm font-medium text-neutral-900 dark:text-white hover:text-neutral-900 dark:hover:text-white transition-colors"
                          >
                            {{ comment.author.name }}
                          </a>
                          <span class="text-xs text-neutral-500 dark:text-neutral-400">
                            {{ formatRelativeTime(comment.created_at) }}
                          </span>
                          <button
                            class="ml-auto p-1 text-neutral-500 dark:text-neutral-400 hover:text-red-400 opacity-100 md:opacity-0 md:group-hover:opacity-100 md:focus:opacity-100 transition-opacity"
                            title="Delete comment"
                            @click="handleDeleteComment(comment.id)"
                          >
                            <Icon name="ph:trash" class="w-3.5 h-3.5" />
                          </button>
                        </div>
                        <div class="text-sm prose prose-sm prose-neutral dark:prose-invert max-w-none" v-html="renderMarkdown(comment.content)" />
                        <button
                          class="text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white mt-1 transition-colors"
                          @click="replyingTo = replyingTo === comment.id ? null : comment.id"
                        >
                          Reply
                        </button>

                        <!-- Reply input -->
                        <div v-if="replyingTo === comment.id" class="mt-2">
                          <div class="flex gap-2">
                            <textarea
                              v-model="replyContent"
                              rows="2"
                              placeholder="Write a reply... (Markdown supported)"
                              class="flex-1 px-3 py-1.5 text-sm bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 placeholder-neutral-500 dark:placeholder-neutral-400 focus:border-neutral-300 dark:focus:border-neutral-600 focus:outline-none resize-none"
                              @keydown.enter.exact.prevent="submitReply(comment.id)"
                            />
                            <button
                              class="self-end px-3 py-1.5 text-xs bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50"
                              :disabled="!replyContent.trim() || submittingComment"
                              @click="submitReply(comment.id)"
                            >
                              Reply
                            </button>
                          </div>
                        </div>

                        <!-- Replies -->
                        <div v-if="comment.replies && comment.replies.length > 0" class="mt-3 space-y-3 pl-4 border-l-2 border-neutral-200 dark:border-neutral-700">
                          <div
                            v-for="reply in comment.replies"
                            :key="reply.id"
                            class="group/reply flex gap-2"
                          >
                            <AgentAvatar v-if="reply.author" :user="reply.author" size="xs" />
                            <div class="flex-1 min-w-0">
                              <div class="flex items-center gap-2 mb-0.5">
                                <a
                                  v-if="reply.author"
                                  :href="memberUrl(reply.author)"
                                  class="text-xs font-medium text-neutral-900 dark:text-white hover:text-neutral-900 dark:hover:text-white transition-colors"
                                >
                                  {{ reply.author.name }}
                                </a>
                                <span class="text-xs text-neutral-500 dark:text-neutral-400">
                                  {{ formatRelativeTime(reply.created_at) }}
                                </span>
                                <button
                                  class="ml-auto p-0.5 text-neutral-500 dark:text-neutral-400 hover:text-red-400 opacity-100 md:opacity-0 md:group-hover/reply:opacity-100 md:focus:opacity-100 transition-opacity"
                                  title="Delete reply"
                                  @click="handleDeleteComment(reply.id)"
                                >
                                  <Icon name="ph:trash" class="w-3 h-3" />
                                </button>
                              </div>
                              <div class="text-xs prose prose-xs prose-neutral dark:prose-invert max-w-none [&_p]:my-0.5" v-html="renderMarkdown(reply.content)" />
                            </div>
                          </div>
                        </div>
                      </div>
                    </div>
                  </div>
                </template>
              </div>

              <!-- Add Comment -->
              <div class="flex gap-2">
                <textarea
                  v-model="newComment"
                  rows="2"
                  placeholder="Add a comment... (Markdown supported)"
                  class="flex-1 px-3 py-2 text-sm bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-700 dark:text-neutral-200 placeholder-neutral-500 dark:placeholder-neutral-400 focus:border-neutral-300 dark:focus:border-neutral-600 focus:outline-none resize-none"
                  @keydown.enter.exact.prevent="submitComment"
                />
                <button
                  aria-label="Add comment"
                  class="self-end px-4 py-2 text-sm bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50"
                  :disabled="!newComment.trim() || submittingComment"
                  @click="submitComment"
                >
                  <Icon v-if="submittingComment" name="ph:spinner" class="w-4 h-4 animate-spin" />
                  <Icon v-else name="ph:paper-plane-tilt" class="w-4 h-4" />
                </button>
              </div>
            </div>
          </div>
    </template>

    <template #footer>
      <!-- Footer -->
      <div v-if="editing" class="flex items-center justify-end gap-3 w-full">
        <Button variant="ghost" @click="cancelEditing">
          Cancel
        </Button>
        <Button :disabled="saving" :loading="saving" @click="saveChanges">
          Save Changes
        </Button>
      </div>

      <!-- Quick Actions -->
      <div v-else class="flex items-center gap-2 w-full">
        <Button
          v-if="firstDoneSlug && !isDoneStatus(task.status)"
          class="flex-1"
          @click="markComplete"
        >
          <Icon name="ph:check" class="w-4 h-4 mr-1" />
          Mark Complete
        </Button>
        <Button
          v-else-if="isDoneStatus(task.status)"
          variant="outline"
          class="flex-1"
          @click="reopenTask"
        >
          <Icon name="ph:arrow-counter-clockwise" class="w-4 h-4 mr-1" />
          Reopen Task
        </Button>
        <Button
          variant="ghost"
          color="error"
          @click="deleteTaskConfirm"
        >
          <Icon name="ph:trash" class="w-4 h-4" />
        </Button>
      </div>
    </template>
  </Slideover>
</template>

<script setup lang="ts">
import { ref, watch, computed } from 'vue'
import { useMemberHref } from '../useMemberHref'
import { useListActions } from '../mutations'
import type { ListComment, ListItem, ListItemStatus, ListStatus, Priority, Schema } from '../types'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import Slideover from '@/components/shared/Slideover.vue'
import { useMarkdown } from '@/composables/useMarkdown'
import { sanitizeHtml } from '@/utils/sanitize'

const markdown = useMarkdown()
const renderMarkdown = (content: string) => sanitizeHtml(markdown.renderMarkdown(content))
const memberUrl = useMemberHref()

const props = defineProps<{
  open: boolean
  task: ListItem
  statuses?: ListStatus[]
  comments: ListComment[]
  loadingComments: boolean
  commentsError?: Error | null
}>()

const emit = defineEmits<{
  'update:open': [value: boolean]
}>()

// Computed v-model for open state
const isOpen = computed({
  get: () => props.open,
  set: (value) => emit('update:open', value),
})

const editing = ref(false)
const actions = useListActions()
const saving = actions.pending
const descriptionPreview = ref(false)
const editedTask = ref({
  title: '',
  description: '',
  status: 'backlog' as ListItemStatus,
  priority: 'medium' as Priority,
  due_date: '' as string,
})

const renderedEditDescription = computed(() =>
  editedTask.value.description ? renderMarkdown(editedTask.value.description) : '<p class="text-neutral-400">Nothing to preview</p>'
)
const renderedViewDescription = computed(() =>
  props.task.description ? renderMarkdown(props.task.description) : ''
)

const newComment = ref('')
const replyContent = ref('')
const replyingTo = ref<string | null>(null)
const submittingComment = ref(false)

const priorityClasses: Record<Priority, string> = {
  low: 'bg-neutral-500/20 text-neutral-400',
  medium: 'bg-blue-500/20 text-blue-400',
  high: 'bg-amber-500/20 text-amber-400',
  urgent: 'bg-red-500/20 text-red-400',
}

const priorityDots: Record<Priority, string> = {
  low: 'bg-neutral-400',
  medium: 'bg-blue-400',
  high: 'bg-amber-400',
  urgent: 'bg-red-400',
}

const statusColorMap: Record<string, { badge: string; dot: string }> = {
  neutral: { badge: 'bg-neutral-500/20 text-neutral-400', dot: 'bg-neutral-400' },
  blue: { badge: 'bg-blue-500/20 text-blue-400', dot: 'bg-blue-400' },
  green: { badge: 'bg-green-500/20 text-green-400', dot: 'bg-green-400' },
  yellow: { badge: 'bg-yellow-500/20 text-yellow-400', dot: 'bg-yellow-400' },
  orange: { badge: 'bg-orange-500/20 text-orange-400', dot: 'bg-orange-400' },
  red: { badge: 'bg-red-500/20 text-red-400', dot: 'bg-red-400' },
  purple: { badge: 'bg-purple-500/20 text-purple-400', dot: 'bg-purple-400' },
  pink: { badge: 'bg-pink-500/20 text-pink-400', dot: 'bg-pink-400' },
}

const getStatusObj = (slug: string) => props.statuses?.find(s => s.slug === slug)
const statusClasses = computed(() => {
  const map: Record<string, string> = {}
  for (const s of props.statuses ?? []) {
    map[s.slug] = statusColorMap[s.color]?.badge ?? 'bg-neutral-500/20 text-neutral-400'
  }
  return map
})
const statusLabels = computed(() => {
  const map: Record<string, string> = {}
  for (const s of props.statuses ?? []) {
    map[s.slug] = s.name
  }
  return map
})
const statusDots = computed(() => {
  const map: Record<string, string> = {}
  for (const s of props.statuses ?? []) {
    map[s.slug] = statusColorMap[s.color]?.dot ?? 'bg-neutral-400'
  }
  return map
})

const isDoneStatus = (slug: string) => getStatusObj(slug)?.is_done ?? false

const sortedStatuses = computed(() =>
  [...(props.statuses ?? [])].sort((a, b) => a.position - b.position)
)

const firstDoneSlug = computed(() =>
  sortedStatuses.value.find(s => s.is_done)?.slug
)

const defaultSlug = computed(() =>
  sortedStatuses.value.find(s => s.is_default && !s.is_done)?.slug ?? sortedStatuses.value.find(s => !s.is_done)?.slug ?? 'backlog'
)

const formatDate = (date: string | null): string => {
  if (!date) return '—'
  const d = new Date(date)
  return d.toLocaleDateString('en-US', {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  })
}

const startEditing = () => {
  editedTask.value = {
    title: props.task.title,
    description: props.task.description,
    status: props.task.status,
    priority: props.task.priority,
    due_date: props.task.due_date ? String(props.task.due_date).slice(0, 10) : '',
  }
  descriptionPreview.value = false
  editing.value = true
}

const cancelEditing = () => {
  editing.value = false
}

async function saveChanges() {
  const title = editedTask.value.title.trim()
  if (!title || saving.value) return

  const patch: Schema['ListItemUpdate'] = {
    title,
    description: editedTask.value.description.trim() || null,
    status: editedTask.value.status !== props.task.status ? editedTask.value.status : undefined,
    priority: editedTask.value.priority,
    due_date: editedTask.value.due_date || null,
  }
  if (await actions.updateItem(props.task.id, patch).catch(() => undefined)) editing.value = false
}

async function markComplete() {
  if (firstDoneSlug.value && !saving.value) {
    await actions.updateItem(props.task.id, { status: firstDoneSlug.value }).catch(() => undefined)
  }
}

async function reopenTask() {
  if (!saving.value) {
    await actions.updateItem(props.task.id, { status: defaultSlug.value }).catch(() => undefined)
  }
}

async function deleteTaskConfirm() {
  if (!confirm('Move this item to trash?')) return
  if (await actions.deleteItem(props.task.id).catch(() => undefined)) emit('update:open', false)
}

async function submitComment() {
  const content = newComment.value.trim()
  if (!content || submittingComment.value) return
  submittingComment.value = true
  try {
    if (await actions.addComment(props.task.id, { content }).catch(() => undefined)) newComment.value = ''
  } finally {
    submittingComment.value = false
  }
}

async function submitReply(parent_id: string) {
  const content = replyContent.value.trim()
  if (!content || submittingComment.value) return
  submittingComment.value = true
  try {
    if (await actions.addComment(props.task.id, { content, parent_id }).catch(() => undefined)) {
      replyContent.value = ''
      replyingTo.value = null
    }
  } finally {
    submittingComment.value = false
  }
}

async function handleDeleteComment(commentId: string) {
  if (confirm('Delete this comment?')) await actions.deleteComment(props.task.id, commentId).catch(() => undefined)
}

const formatDueDate = (dateStr: string): string => {
  const date = new Date(dateStr + (dateStr.length === 10 ? 'T00:00:00' : ''))
  const now = new Date()
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate())
  const target = new Date(date.getFullYear(), date.getMonth(), date.getDate())
  const diffDays = Math.round((target.getTime() - today.getTime()) / (1000 * 60 * 60 * 24))

  if (diffDays < 0) return `Overdue (${date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })})`
  if (diffDays === 0) return 'Today'
  if (diffDays === 1) return 'Tomorrow'
  if (diffDays < 7) return date.toLocaleDateString('en-US', { weekday: 'long' })
  return date.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' })
}

const dueDateColorClass = computed(() => {
  if (!props.task.due_date || isDoneStatus(props.task.status)) return 'text-neutral-500 dark:text-neutral-400'
  const date = new Date(props.task.due_date + (String(props.task.due_date).length === 10 ? 'T00:00:00' : ''))
  const now = new Date()
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate())
  const target = new Date(date.getFullYear(), date.getMonth(), date.getDate())
  const diffDays = Math.round((target.getTime() - today.getTime()) / (1000 * 60 * 60 * 24))

  if (diffDays < 0) return 'text-red-600 dark:text-red-400'
  if (diffDays === 0) return 'text-orange-600 dark:text-orange-400'
  if (diffDays === 1) return 'text-yellow-600 dark:text-yellow-400'
  return 'text-neutral-500 dark:text-neutral-400'
})

const formatRelativeTime = (date: string | null): string => {
  if (!date) return ''
  const d = new Date(date)
  const now = new Date()
  const diffMs = now.getTime() - d.getTime()
  const diffMins = Math.floor(diffMs / 60000)
  const diffHours = Math.floor(diffMs / 3600000)
  const diffDays = Math.floor(diffMs / 86400000)

  if (diffMins < 1) return 'just now'
  if (diffMins < 60) return `${diffMins}m ago`
  if (diffHours < 24) return `${diffHours}h ago`
  if (diffDays < 7) return `${diffDays}d ago`
  return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
}

// Reset state when dialog opens/closes
watch(() => props.open, (open) => {
  if (!open) {
    newComment.value = ''
    replyContent.value = ''
    replyingTo.value = null
    editing.value = false
    descriptionPreview.value = false
  }
}, { immediate: true })
</script>
