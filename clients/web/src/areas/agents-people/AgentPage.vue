<template>
  <div class="h-full overflow-y-auto">
    <div class="max-w-4xl mx-auto p-4 sm:p-6">
      <!-- Back button -->
      <button
        type="button"
        class="flex items-center gap-2 text-sm text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white mb-6 transition-colors"
        @click="goBack"
      >
        <Icon name="ph:arrow-left" class="w-4 h-4" />
        Back
      </button>

      <p v-if="failure" role="alert" class="mb-4 text-sm text-red-600 dark:text-red-400">{{ failure }}</p>

      <!-- Loading State -->
      <div v-if="loading" class="space-y-6">
        <SharedSkeleton custom-class="h-32 rounded-xl" />
        <div class="flex gap-2">
          <SharedSkeleton v-for="i in 7" :key="i" custom-class="w-24 h-9 rounded-lg" />
        </div>
        <SharedSkeleton custom-class="h-96 rounded-xl" />
      </div>

      <template v-else-if="agent">
        <!-- Sleep Status Banner -->
        <div
          v-if="agent.sleeping_until"
          class="mb-4 flex items-center justify-between gap-3 px-4 py-3 rounded-xl bg-amber-50 dark:bg-amber-900/20 border border-amber-200 dark:border-amber-800"
        >
          <div class="flex items-center gap-3 min-w-0">
            <Icon name="ph:moon" class="w-5 h-5 text-amber-600 dark:text-amber-400 shrink-0" />
            <div class="min-w-0">
              <p class="text-sm font-medium text-amber-800 dark:text-amber-200">
                Sleeping until {{ new Date(agent.sleeping_until).toLocaleString() }}
              </p>
              <p v-if="agent.sleeping_reason" class="text-xs text-amber-600 dark:text-amber-400 truncate">
                {{ agent.sleeping_reason }}
              </p>
            </div>
          </div>
          <button
            type="button"
            class="shrink-0 px-3 py-1.5 text-sm font-medium rounded-lg bg-amber-600 text-white hover:bg-amber-700 transition-colors"
            v-if="canManage"
            @click="showFailure(handleSleepChange({ sleeping_until: null, sleeping_reason: null }))"
          >
            <Icon name="ph:sun" class="w-4 h-4 mr-1 inline" />
            Wake Up
          </button>
        </div>

        <!-- Simplified Header -->
        <div class="flex flex-wrap items-center justify-between gap-3 mb-6">
          <div class="flex items-center gap-4">
            <AgentAvatar
              :user="avatar!"
              size="xl"
              shape="rounded"
              :show-status="true"
              :show-tooltip="false"
            />
            <div>
              <div class="flex items-center gap-2">
                <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">
                  {{ agent.identity?.name || agent.name }}
                </h1>
                <span class="px-2 py-0.5 text-xs font-medium rounded-full bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400 capitalize">
                  {{ agent.identity?.type || agent.agent_type }}
                </span>
              </div>
              <p class="text-sm text-neutral-500 dark:text-neutral-400 mt-0.5">
                {{ statusLabel }}
              </p>
            </div>
          </div>

          <div class="flex items-center gap-2">
            <a
              :href="messageUrl(agent.id)"
              class="flex items-center gap-1.5 px-3 py-1.5 text-sm font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
            >
              <Icon name="ph:chat-circle" class="w-4 h-4" />
              Message
            </a>
            <button
              type="button"
              :class="[
                'flex items-center gap-1.5 px-3 py-1.5 text-sm font-medium rounded-md transition-colors',
                agent.status === 'working'
                  ? 'text-amber-600 dark:text-amber-400 hover:bg-amber-50 dark:hover:bg-amber-900/20'
                  : 'text-green-600 dark:text-green-400 hover:bg-green-50 dark:hover:bg-green-900/20'
              ]"
              v-if="canManage"
              @click="togglePause"
            >
              <Icon :name="agent.status === 'working' ? 'ph:pause' : 'ph:play'" class="w-4 h-4" />
              {{ agent.status === 'working' ? 'Pause' : 'Resume' }}
            </button>
          </div>
        </div>

        <!-- Tabs -->
        <div class="flex gap-1 mb-6 overflow-x-auto pb-1">
          <button
            v-for="tab in tabs"
            :key="tab.id"
            type="button"
            :class="[
              'px-3 py-1.5 rounded-md text-sm font-medium transition-colors whitespace-nowrap',
              activeTab === tab.id
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white hover:bg-neutral-100 dark:hover:bg-neutral-800'
            ]"
            @click="activeTab = tab.id"
          >
            {{ tab.label }}
          </button>
        </div>

        <!-- Tab Content -->
        <div class="min-h-[500px]">
          <!-- Overview Tab -->
          <div v-if="activeTab === 'overview'" class="space-y-6">
            <AgentIdentityCard :agent="agent" />

            <!-- Manager & Direct Reports -->
            <section v-if="agent.manager || agent.direct_reports.length > 0">
              <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3">Hierarchy</h3>
              <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 divide-y divide-neutral-200 dark:divide-neutral-700">
                <!-- Manager -->
                <div v-if="agent.manager" class="px-4 py-3 flex items-center gap-3">
                  <AgentAvatar
                    :user="participantAvatar(agent.manager)"
                    size="sm"
                    shape="rounded"
                    :show-status="false"
                    :show-tooltip="false"
                  />
                  <div class="flex-1 min-w-0">
                    <p class="text-xs text-neutral-500 dark:text-neutral-400">Reports to</p>
                    <RouterLink
                      :to="memberUrl(agent.manager)"
                      class="text-sm font-medium text-neutral-900 dark:text-white hover:underline"
                    >
                      {{ agent.manager.name }}
                    </RouterLink>
                  </div>
                  <Icon name="ph:arrow-up-right" class="w-4 h-4 text-neutral-400 shrink-0" />
                </div>

                <!-- Direct Reports -->
                <div v-if="agent.direct_reports.length > 0" class="p-4 space-y-2">
                  <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-2">
                    {{ agent.direct_reports.length }} direct report{{ agent.direct_reports.length !== 1 ? 's' : '' }}
                  </p>
                  <RouterLink
                    v-for="report in agent.direct_reports"
                    :key="report.id"
                    :to="agentUrl(report.id)"
                    class="flex items-center gap-3 px-3 py-2 rounded-lg hover:bg-neutral-100 dark:hover:bg-neutral-700 transition-colors"
                  >
                    <AgentAvatar
                      :user="participantAvatar(report)"
                      size="xs"
                      shape="rounded"
                      :show-status="true"
                      :show-tooltip="false"
                    />
                    <div class="flex-1 min-w-0">
                      <p class="text-sm font-medium text-neutral-900 dark:text-white truncate">{{ report.name }}</p>
                      <p class="text-xs text-neutral-500 dark:text-neutral-400 capitalize">{{ report.agent_type || 'agent' }}</p>
                    </div>
                    <span
                      :class="[
                        'w-2 h-2 rounded-full shrink-0',
                        report.status === 'working' || report.status === 'idle' ? 'bg-green-500' : 'bg-neutral-400'
                      ]"
                    />
                  </RouterLink>
                </div>
              </div>
            </section>

            <!-- Delegation Queue -->
            <section v-if="agent.awaiting_delegation_ids.length > 0">
              <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3">
                Awaiting Delegations
                <span class="ml-1.5 px-1.5 py-0.5 text-xs font-medium rounded-full bg-amber-100 dark:bg-amber-900/30 text-amber-600 dark:text-amber-400">
                  {{ agent.awaiting_delegation_ids.length }}
                </span>
              </h3>
              <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 divide-y divide-neutral-200 dark:divide-neutral-700">
                <div
                  v-for="delegationId in agent.awaiting_delegation_ids"
                  :key="delegationId"
                  class="px-4 py-3 flex items-center gap-3 cursor-pointer hover:bg-neutral-100 dark:hover:bg-neutral-700/50 transition-colors"
                  @click="openTaskDetail(delegationId)"
                >
                  <Icon name="ph:arrow-bend-up-right" class="w-4 h-4 text-amber-500 shrink-0" />
                  <span class="text-sm text-neutral-600 dark:text-neutral-300 truncate">{{ delegationId }}</span>
                  <Icon name="ph:arrow-right" class="w-3.5 h-3.5 text-neutral-400 shrink-0 ml-auto" />
                </div>
              </div>
            </section>

            <!-- Current Task -->
            <section v-if="agent.current_task">
              <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3">Current Task</h3>
              <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl p-4 border border-neutral-200 dark:border-neutral-700">
                <p class="text-sm text-neutral-900 dark:text-white">{{ agent.current_task }}</p>
              </div>
            </section>

            <!-- Recent Activity -->
            <section>
              <div class="flex items-center justify-between mb-3">
                <h3 class="text-sm font-medium text-neutral-900 dark:text-white">Recent Activity</h3>
                <button
                  type="button"
                  class="text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300"
                  @click="activeTab = 'activity'"
                >
                  View all
                </button>
              </div>
              <p v-if="!recentActivity.length" class="text-sm text-neutral-500 dark:text-neutral-400">No recent activity.</p>
              <div v-else class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 divide-y divide-neutral-200 dark:divide-neutral-700">
                <div
                  v-for="activity in recentActivity"
                  :key="activity.id"
                  class="px-4 py-3 flex items-center gap-3"
                >
                  <div
                    :class="[
                      'w-8 h-8 rounded-lg flex items-center justify-center shrink-0',
                      activity.type === 'completed' ? 'bg-green-100 dark:bg-green-900/30' : 'bg-neutral-100 dark:bg-neutral-700'
                    ]"
                  >
                    <Icon
                      :name="activity.type === 'completed' ? 'ph:check' : 'ph:clock'"
                      :class="[
                        'w-4 h-4',
                        activity.type === 'completed' ? 'text-green-600 dark:text-green-400' : 'text-neutral-500 dark:text-neutral-400'
                      ]"
                    />
                  </div>
                  <div class="flex-1 min-w-0">
                    <p class="text-sm text-neutral-900 dark:text-white truncate">{{ activity.description }}</p>
                    <p class="text-xs text-neutral-500 dark:text-neutral-400">{{ formatTimeAgo(activity.timestamp) }}</p>
                  </div>
                </div>
                <div v-if="recentActivity.length === 0" class="px-4 py-6 text-center">
                  <p class="text-sm text-neutral-500 dark:text-neutral-400">No recent activity</p>
                </div>
              </div>
            </section>
          </div>

          <!-- Tasks Tab -->
          <div v-if="activeTab === 'tasks'" class="space-y-3">
            <div v-if="agentTasks.length === 0" class="text-center py-12">
              <Icon name="ph:check-square" class="w-12 h-12 mx-auto text-neutral-300 dark:text-neutral-600 mb-3" />
              <p class="text-sm text-neutral-500 dark:text-neutral-400">No tasks assigned to this agent</p>
            </div>
            <div
              v-for="task in agentTasks"
              :key="task.id"
              class="p-4 bg-olympus-elevated rounded-lg border border-neutral-200 dark:border-neutral-700 cursor-pointer hover:border-neutral-300 dark:hover:border-neutral-600 transition-colors"
              @click="openTaskDetail(task.id)"
            >
              <div class="flex items-start justify-between gap-4">
                <div class="flex-1 min-w-0">
                  <div class="flex items-center gap-2 mb-1">
                    <span
                      :class="[
                        'inline-flex items-center gap-1.5 px-2 py-0.5 text-xs font-medium rounded-full',
                        taskStatusClasses[task.status]
                      ]"
                    >
                      <span :class="['w-1.5 h-1.5 rounded-full', taskStatusDots[task.status]]" />
                      {{ task.status }}
                    </span>
                    <span class="text-xs text-neutral-400 dark:text-neutral-500">
                      {{ task.type }}
                    </span>
                  </div>
                  <h4 class="font-medium text-neutral-900 dark:text-white truncate">
                    {{ task.title }}
                  </h4>
                  <p v-if="task.description" class="text-sm text-neutral-500 dark:text-neutral-400 line-clamp-1 mt-1">
                    {{ task.description }}
                  </p>
                </div>
                <div class="flex flex-col items-end gap-2 shrink-0">
                  <Icon :name="taskTypeIcons[task.type] || 'ph:gear'" class="w-4 h-4 text-neutral-400" />
                  <span v-if="task.step_count" class="text-xs text-neutral-400">
                    {{ task.completed_step_count }}/{{ task.step_count }} steps
                  </span>
                </div>
              </div>
            </div>
          </div>

          <!-- Identity Tab -->
          <div v-if="activeTab === 'identity' && canReadIdentity">
            <p v-if="identityLoading" role="status">Loading prompt files…</p>
            <p v-else-if="identityError" role="alert">{{ identityError.message }}</p>
            <AgentIdentityFiles
              v-else
              :key="agent.id"
              :editable="canManage"
              :files="identityFiles ?? []"
              :saving="identityFileSaving"
              @save="saveIdentityFile"
            />
          </div>

          <!-- Capabilities Tab -->
          <div v-if="activeTab === 'capabilities'">
            <AgentCapabilities
              :editable="isAdmin"
              :can-manage="canManage"
              :key="agent.id"
              :capabilities="agent.tools"
              :app-groups="agent.tool_groups"
              :vfs-policy="agent.vfs_policy"
              :enabled-integrations="agent.grants.integration_keys"
              :must-wait-for-approval="agent.must_wait_for_approval"
              :channel-permissions="agent.grants.channel_ids"
              :folder-permissions="agent.grants.document_folder_ids"
              :file-folder-permissions="agent.grants.file_folder_ids"
              :agent-channels="agent.channels"
              :document-folders="agent.document_folders"
              :file-folders="agent.file_folders"
              :on-integrations-change="keys => access('integrations', keys)"
              :on-tool-grants-change="handleToolPermissions"
              :on-channels-change="keys => access('channels', keys)"
              :on-folders-change="keys => access('document-folders', keys)"
              :on-file-folders-change="keys => access('file-folders', keys)"
              :on-approval-change="value => update({ must_wait_for_approval: value })"
            />
          </div>

          <!-- Activity Tab -->
          <div v-if="activeTab === 'activity'" class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700">
            <div class="p-4 border-b border-neutral-200 dark:border-neutral-700">
              <h2 class="text-sm font-medium text-neutral-900 dark:text-white">Activity Log</h2>
            </div>
            <div class="max-h-[600px] overflow-y-auto divide-y divide-neutral-200 dark:divide-neutral-700">
              <div
                v-for="activity in activityLog"
                :key="activity.id"
                class="px-4 py-3 flex items-center gap-3"
              >
                <div
                  :class="[
                    'w-8 h-8 rounded-lg flex items-center justify-center shrink-0',
                    getActivityBg(activity.type)
                  ]"
                >
                  <Icon
                    :name="getActivityIcon(activity.type)"
                    :class="['w-4 h-4', getActivityColor(activity.type)]"
                  />
                </div>
                <div class="flex-1 min-w-0">
                  <p class="text-sm text-neutral-900 dark:text-white">{{ activity.description }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    {{ formatDateTime(activity.timestamp) }}
                    <span v-if="activity.duration"> · {{ formatDuration(activity.duration) }}</span>
                  </p>
                </div>
                <span
                  :class="[
                    'px-2 py-0.5 rounded text-xs font-medium capitalize shrink-0',
                    getActivityBadge(activity.type)
                  ]"
                >
                  {{ activity.type === 'working' ? 'In Progress' : activity.type }}
                </span>
              </div>
              <div v-if="activityLog.length === 0" class="p-8 text-center">
                <Icon name="ph:activity" class="w-8 h-8 text-neutral-300 dark:text-neutral-600 mx-auto mb-2" />
                <p class="text-sm text-neutral-500 dark:text-neutral-400">No activity recorded</p>
              </div>
            </div>
          </div>

          <!-- Settings Tab -->
          <div v-if="activeTab === 'settings'">
            <AgentSettingsPanel
              :can-manage="canManage"
              :can-reassign="isAdmin"
              :brain="agent.brain"
              :agent-id="agent.id"
              :manager-id="agent.manager_id"
              :manager="agent.manager"
              :sleeping-until="agent.sleeping_until"
              :sleeping-reason="agent.sleeping_reason"
              :on-brain-change="brain => update({ brain })"
              :on-manager-change="manager_id => update({ manager_id })"
              :on-sleep-change="handleSleepChange"
              @reset-memory="resetAgentMemory"
              @pause-agent="togglePause"
              @delete-agent="deleteAgentHandler"
            />
          </div>
        </div>
      </template>

      <div v-else-if="loadError && !isUnavailableResource(loadError)" class="text-center py-20">
        <p role="alert">{{ loadError.message }}</p>
        <button type="button" class="mt-3 underline" @click="record.refetch(); overview.refetch()">Retry</button>
      </div>
      <!-- Not Found -->
      <div v-else class="text-center py-20">
        <Icon name="ph:robot" class="w-12 h-12 mx-auto text-neutral-300 dark:text-neutral-600 mb-3" />
        <h2 class="text-lg font-semibold text-neutral-900 dark:text-white mb-1">Agent not found</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">The agent you're looking for doesn't exist.</p>
      </div>
    </div>

  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import SharedSkeleton from '@/components/shared/Skeleton.vue'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import AgentIdentityCard from './AgentIdentityCard.vue'
import AgentIdentityFiles from './AgentIdentityFiles.vue'
import AgentCapabilities from './AgentCapabilities.vue'
import AgentSettingsPanel from './AgentSettingsPanel.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useSession } from '@/session/runtime'
import { useAreaLinks } from './navigation'
import { useAgentDetail, useIdentityFiles, type IdentityFile } from './queries'
import { useAgentMutations } from './mutations'
import { isUnavailableResource } from '@/api/errors'
import type { components } from '@/api/schema'

const props = defineProps<{ id: string }>()
const router = useRouter()
const { id: workspaceId, workspace, role, isAdmin } = useCurrentWorkspace()
const { data: session } = useSession()
const { agentUrl, memberUrl, messageUrl, taskUrl } = useAreaLinks()
const { record, overview } = useAgentDetail(() => props.id)
const mutations = useAgentMutations()
const failure = ref('')
const loading = computed(() => record.isPending.value || overview.isPending.value)
const loadError = computed(() => record.error.value ?? overview.error.value)
const agent = computed(() => record.data.value && overview.data.value
  ? { ...record.data.value, ...overview.data.value }
  : null)
const avatar = computed(() => agent.value && ({
  id: agent.value.id, name: agent.value.name, type: 'agent' as const,
  avatar: agent.value.avatar_url ?? undefined,
  status: agent.value.status ?? undefined,
  agentType: agent.value.agent_type ?? undefined,
  currentTask: agent.value.current_task ?? undefined,
}))
function participantAvatar(person: NonNullable<components['schemas']['AgentOverview']['manager']>) {
  return {
    id: person.id, name: person.name, type: person.type,
    avatar: person.avatar_url ?? undefined,
    status: person.status ?? undefined,
    agentType: person.agent_type ?? undefined,
  }
}
const isManager = computed(() => !!agent.value && agent.value.manager_id === session.value?.user.id)
const canManage = computed(() => isAdmin.value || (!!role.value && role.value !== 'viewer' && isManager.value))
const canReadIdentity = computed(() => isAdmin.value || isManager.value)
const allTabs = [
  { id: 'overview', label: 'Overview' },
  { id: 'tasks', label: 'Tasks' },
  { id: 'identity', label: 'Identity' },
  { id: 'capabilities', label: 'Capabilities' },
  { id: 'activity', label: 'Activity' },
  { id: 'settings', label: 'Settings' },
] as const
const tabs = computed(() => allTabs.filter(tab => tab.id !== 'identity' || canReadIdentity.value))
const activeTab = ref<(typeof allTabs)[number]['id']>('overview')
const identity = useIdentityFiles(() => props.id, () => activeTab.value === 'identity' && canReadIdentity.value)
const { data: identityFiles, error: identityError, isPending: identityLoading } = identity
const identityFileSaving = mutations.identity.isPending
watch([workspaceId, () => props.id], () => {
  activeTab.value = 'overview'
  failure.value = ''
})

const statusLabel = computed(() => {
  if (!agent.value) return 'Unknown'
  if (agent.value.status === 'working' && agent.value.current_task) {
    return `Working on ${agent.value.current_task}`
  }
  switch (agent.value.status) {
    case 'working':
      return 'Working'
    case 'online':
    case 'idle':
      return 'Available'
    case 'paused':
      return 'Paused'
    case 'awaiting_approval':
      return 'Waiting for approval'
    default:
      return 'Offline'
  }
})

const agentTasks = computed(() => agent.value?.recent_tasks ?? [])
const activityLog = computed(() => agentTasks.value
  .filter(task => task.status === 'completed' || task.status === 'active')
  .map(task => ({
    id: task.id,
    type: task.status === 'completed' ? 'completed' : 'working',
    description: task.title,
    timestamp: task.completed_at ?? task.started_at ?? task.created_at,
    duration: task.started_at && task.completed_at
      ? Math.max(0, Math.round((Date.parse(task.completed_at) - Date.parse(task.started_at)) / 1000))
      : undefined,
  })))
const recentActivity = computed(() => activityLog.value.slice(0, 5))
const goBack = () => router.back()
const target = () => {
  if (!workspaceId.value) throw new Error('No workspace selected.')
  return { workspace: workspaceId.value, agent: props.id }
}

/** Rejections remain visible and are rethrown only to callers that own a draft. */
async function perform<T>(action: () => Promise<T>): Promise<T> {
  failure.value = ''
  try {
    return await action()
  } catch (error) {
    failure.value = error instanceof Error ? error.message : 'Unable to save changes.'
    throw error
  }
}
const showFailure = (action: Promise<unknown>) => { void action.catch(() => {}) }
const update = (body: components['schemas']['AgentUpdate']) =>
  perform(() => mutations.update.mutateAsync({ ...target(), body }))
const handleSleepChange = (data: { sleeping_until: string | null; sleeping_reason: string | null }) => update(data)
const togglePause = () => showFailure(update({ status: agent.value?.status === 'working' ? 'idle' : 'working' }))
const saveIdentityFile = (kind: IdentityFile['kind'], content: string) =>
  showFailure(perform(() => mutations.identity.mutateAsync({ ...target(), kind, content })))
const access = (scope: 'integrations' | 'channels' | 'document-folders' | 'file-folders', keys: string[]) =>
  perform(() => mutations.access.mutateAsync({ ...target(), scope, keys }))
const handleToolPermissions = (grants: components['schemas']['AgentToolGrantSet']['grants']) =>
  perform(() => mutations.tools.mutateAsync({ ...target(), grants }))
const resetAgentMemory = () => saveIdentityFile('memory', '# Long-term Memory\n\n(Cleared)')
const deleteAgentHandler = () => {
  if (!confirm('Are you sure you want to delete this agent?')) return
  showFailure(perform(async () => {
    await mutations.remove.mutateAsync(target())
    await router.push({ name: 'org', params: { ws: workspace.value?.slug } })
  }))
}

const formatTimeAgo = (dateString: string): string => {
  const date = new Date(dateString)
  if (isNaN(date.getTime())) return ''
  const now = new Date()
  const diffMs = now.getTime() - date.getTime()
  const diffMins = Math.floor(diffMs / 60000)
  const diffHours = Math.floor(diffMs / 3600000)
  const diffDays = Math.floor(diffMs / 86400000)

  if (diffMins < 1) return 'just now'
  if (diffMins < 60) return `${diffMins}m ago`
  if (diffHours < 24) return `${diffHours}h ago`
  return `${diffDays}d ago`
}

const formatDateTime = (dateString: string) => {
  const date = new Date(dateString)
  return date.toLocaleString('en-US', {
    month: 'short',
    day: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  })
}

const formatDuration = (seconds: number) => {
  if (seconds < 60) return `${seconds}s`
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`
  return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`
}

const getActivityIcon = (type: string) => {
  switch (type) {
    case 'completed': return 'ph:check'
    case 'working': return 'ph:spinner'
    default: return 'ph:clock'
  }
}

const getActivityBg = (type: string) => {
  switch (type) {
    case 'completed': return 'bg-green-100 dark:bg-green-900/30'
    case 'working': return 'bg-blue-100 dark:bg-blue-900/30'
    default: return 'bg-neutral-100 dark:bg-neutral-700'
  }
}

const getActivityColor = (type: string) => {
  switch (type) {
    case 'completed': return 'text-green-600 dark:text-green-400'
    case 'working': return 'text-blue-600 dark:text-blue-400 animate-spin'
    default: return 'text-neutral-500 dark:text-neutral-400'
  }
}

const getActivityBadge = (type: string) => {
  switch (type) {
    case 'completed': return 'bg-green-100 dark:bg-green-900/30 text-green-600 dark:text-green-400'
    case 'working': return 'bg-blue-100 dark:bg-blue-900/30 text-blue-600 dark:text-blue-400'
    default: return 'bg-neutral-100 dark:bg-neutral-700 text-neutral-500 dark:text-neutral-400'
  }
}

// Task helpers
const taskStatusClasses: Record<string, string> = {
  pending: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-400',
  active: 'bg-yellow-100 dark:bg-yellow-900/30 text-yellow-600 dark:text-yellow-400',
  paused: 'bg-orange-100 dark:bg-orange-900/30 text-orange-600 dark:text-orange-400',
  completed: 'bg-green-100 dark:bg-green-900/30 text-green-600 dark:text-green-400',
  failed: 'bg-red-100 dark:bg-red-900/30 text-red-600 dark:text-red-400',
  cancelled: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-500 dark:text-neutral-500',
}

const taskStatusDots: Record<string, string> = {
  pending: 'bg-neutral-400',
  active: 'bg-yellow-500',
  paused: 'bg-orange-500',
  completed: 'bg-green-500',
  failed: 'bg-red-500',
  cancelled: 'bg-neutral-400',
}

const taskTypeIcons: Record<string, string> = {
  ticket: 'ph:ticket',
  request: 'ph:envelope-simple',
  analysis: 'ph:chart-line',
  content: 'ph:article',
  research: 'ph:magnifying-glass',
  custom: 'ph:gear',
}

const openTaskDetail = (id: string) => window.location.assign(taskUrl(id))
</script>
