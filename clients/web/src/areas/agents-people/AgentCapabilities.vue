<template>
  <div class="space-y-6">
    <!-- Approval policy (behaviour modes were removed; see Product Direction pillar 5) -->
    <section>
      <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-1">Approval Policy</h3>
      <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 p-4">
        <p class="text-xs text-neutral-500 dark:text-neutral-400">
          Reads and edits that can be undone run directly. Other actions follow the workspace's approval policy. A rule below can change this for one tool.
        </p>
      </div>
    </section>

    <!-- Approval Behavior -->
    <section>
      <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-1">Approval Behavior</h3>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">Controls whether the agent must wait for approval decisions</p>
      <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 p-4">
        <div class="flex items-center justify-between">
          <div>
            <p class="text-sm font-medium text-neutral-900 dark:text-white">Must wait for approvals</p>
            <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">
              {{ localMustWait
                ? 'Agent always pauses when a tool requires approval'
                : 'Agent decides based on context whether to wait or continue' }}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            :aria-checked="localMustWait"
            aria-label="Must wait for approvals"
            :class="[
              'relative inline-flex h-5 w-9 items-center rounded-full transition-colors',
              localMustWait
                ? 'bg-amber-500'
                : 'bg-neutral-300 dark:bg-neutral-600'
            ]"
            :disabled="!canManage || saving"
            @click="handleMustWaitChange"
          >
            <span
              :class="[
                'inline-block h-3.5 w-3.5 rounded-full bg-white transition-transform',
                localMustWait ? 'translate-x-[18px]' : 'translate-x-[3px]'
              ]"
            />
          </button>
        </div>
      </div>
    </section>

    <!-- Capabilities -->
    <section>
      <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-1">Capabilities</h3>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
        A tool on Default follows the workspace's approval policy. Any other choice is a rule for this agent only.
      </p>
      <div class="border-y border-neutral-200 dark:border-neutral-700 divide-y divide-neutral-200 dark:divide-neutral-700">
        <div
          v-for="group in groupedTools"
          :key="group.name"
          :class="group.is_integration && !isIntegrationEnabled(group.name) ? 'opacity-50' : ''"
        >
          <!-- Group header -->
          <div class="flex items-center">
            <button
              type="button"
              class="flex-1 min-w-0 py-3 flex items-center gap-3 text-left"
              :aria-expanded="isOpen(group)"
              :disabled="group.is_integration && !isIntegrationEnabled(group.name)"
              @click="toggleGroup(group.name)"
            >
              <Icon
                :name="group.logo_url || group.icon"
                class="w-4 h-4 shrink-0 text-neutral-500 dark:text-neutral-400"
              />
              <span class="flex-1 min-w-0">
                <span class="block text-sm font-medium text-neutral-900 dark:text-white">{{ group.name }}</span>
                <span class="block text-xs text-neutral-500 dark:text-neutral-400">{{ group.description }}</span>
              </span>
              <span class="shrink-0 text-xs text-neutral-500 dark:text-neutral-400">{{ ruleCount(group.tools) }}</span>
              <Icon
                name="ph:caret-right"
                :class="[
                  'w-4 h-4 shrink-0 text-neutral-400 dark:text-neutral-500 transition-transform',
                  isOpen(group) ? 'rotate-90' : ''
                ]"
              />
            </button>

            <!-- Integration master toggle -->
            <button
              v-if="group.is_integration"
              type="button"
              role="switch"
              :aria-checked="isIntegrationEnabled(group.name)"
              :aria-label="`Use ${group.name}`"
              :class="[
                'relative inline-flex h-5 w-9 items-center rounded-full transition-colors shrink-0 ml-3',
                isIntegrationEnabled(group.name)
                  ? 'bg-green-500'
                  : 'bg-neutral-300 dark:bg-neutral-600'
              ]"
              :disabled="!editable || saving"
              @click.stop="toggleIntegration(group.name)"
            >
              <span
                :class="[
                  'inline-block h-3.5 w-3.5 rounded-full bg-white transition-transform',
                  isIntegrationEnabled(group.name) ? 'translate-x-[18px]' : 'translate-x-[3px]'
                ]"
              />
            </button>
          </div>

          <!-- Group tools -->
          <ul
            v-if="isOpen(group)"
            class="pl-7 border-t border-neutral-200 dark:border-neutral-700 divide-y divide-neutral-200 dark:divide-neutral-700"
          >
            <li v-for="tool in group.tools" :key="tool.id" class="py-3 flex items-center gap-3">
              <div class="flex-1 min-w-0">
                <p class="text-sm text-neutral-900 dark:text-white break-words">
                  {{ tool.name }}
                  <span class="ml-1 text-xs text-neutral-500 dark:text-neutral-400">{{ tool.type }}</span>
                </p>
                <p
                  v-if="tool.description"
                  class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5 line-clamp-2"
                  :title="tool.description"
                >
                  {{ tool.description }}
                </p>
                <p
                  v-if="!(tool.id in toolChanges) && outcome(tool)"
                  class="text-xs text-neutral-700 dark:text-neutral-200 mt-0.5"
                >
                  {{ outcome(tool) }}
                </p>
              </div>
              <Select
                size="sm"
                class="shrink-0"
                :label="`Rule for ${tool.name}`"
                :items="choices"
                :model-value="choiceOf(tool.rule)"
                :disabled="!editable || saving"
                @update:model-value="setRule(tool.id, $event as Choice)"
              />
            </li>
          </ul>
        </div>

        <p v-if="tools.length === 0" class="py-6 text-sm text-center text-neutral-500 dark:text-neutral-400">
          No tools available
        </p>
      </div>

      <!-- Save button for tools -->
      <div v-if="toolsDirty" class="flex justify-end mt-2">
        <button
          type="button"
          class="px-3 py-1.5 text-xs font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
          :disabled="!editable || saving"
          @click="saveToolPermissions"
        >
          Save tool permissions
        </button>
      </div>
    </section>

    <!-- Effective VFS Access -->
    <section>
      <div class="flex items-center justify-between mb-1">
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white">Effective VFS access</h3>
        <span
          :class="[
            'text-[11px] font-medium px-2 py-0.5 rounded',
            vfsPolicy?.interface_enabled
              ? 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-300'
              : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-500 dark:text-neutral-400'
          ]"
        >
          {{ vfsPolicy?.interface_enabled ? 'Enabled' : 'Disabled' }}
        </span>
      </div>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
        {{ vfsSummaryText }}
      </p>

      <div class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 overflow-hidden">
        <div class="hidden sm:grid sm:grid-cols-[1.1fr_1.5fr_1.2fr_0.8fr] gap-3 px-4 py-2 border-b border-neutral-200 dark:border-neutral-700 text-[10px] font-medium uppercase tracking-wider text-neutral-400 dark:text-neutral-500">
          <span>Mount</span>
          <span>Scope</span>
          <span>Actions</span>
          <span>Approval</span>
        </div>
        <div class="divide-y divide-neutral-200 dark:divide-neutral-700">
          <div
            v-for="row in vfsRows"
            :key="row.mount"
            class="grid grid-cols-1 sm:grid-cols-[1.1fr_1.5fr_1.2fr_0.8fr] gap-3 px-4 py-3 items-start"
          >
            <div class="min-w-0">
              <div class="flex items-center gap-2">
                <span
                  :class="[
                    'w-1.5 h-1.5 rounded-full shrink-0',
                    row.status === 'enabled'
                      ? 'bg-green-500'
                      : row.status === 'limited'
                        ? 'bg-amber-500'
                        : 'bg-neutral-300 dark:bg-neutral-600'
                  ]"
                />
                <p class="text-sm font-medium text-neutral-900 dark:text-white truncate">{{ row.mount }}</p>
              </div>
              <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-0.5 truncate">{{ row.path }}</p>
            </div>
            <div class="min-w-0">
              <p class="text-sm text-neutral-700 dark:text-neutral-300">{{ row.scope }}</p>
              <p v-if="row.reason" class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">{{ row.reason }}</p>
            </div>
            <div class="flex flex-wrap gap-1.5">
              <span
                v-for="action in row.actions"
                :key="action"
                class="px-1.5 py-0.5 rounded text-[10px] font-medium bg-white dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300 border border-neutral-200 dark:border-neutral-600"
              >
                {{ action }}
              </span>
            </div>
            <p class="text-sm text-neutral-700 dark:text-neutral-300">
              <span class="sm:hidden">Approval: </span>{{ row.approval }}
            </p>
          </div>
        </div>
      </div>
    </section>

    <!-- Channel Access -->
    <section>
      <div class="flex items-center justify-between mb-1">
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white">Channel Access</h3>
        <button
          type="button"
          class="text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-200"
          @click="channelSectionOpen = !channelSectionOpen"
        >
          {{ channelSectionOpen ? 'Collapse' : 'Configure' }}
        </button>
      </div>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
        {{ localChannelIds.length === 0
          ? 'Unrestricted — agent can send to all channels it belongs to'
          : `Restricted to ${localChannelIds.length} channel(s)` }}
      </p>

      <div v-if="channelSectionOpen" class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 p-4">
        <div class="flex items-center gap-2 mb-3">
          <button
            type="button"
            class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
            :disabled="!editable || saving"
            @click="selectAllChannels"
          >
            Select all
          </button>
          <span class="text-neutral-300 dark:text-neutral-600">|</span>
          <button
            type="button"
            class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
            :disabled="!editable || saving"
            @click="clearChannels"
          >
            Clear (unrestricted)
          </button>
        </div>
        <div class="space-y-2 max-h-48 overflow-y-auto">
          <label
            v-for="ch in agentChannels"
            :key="ch.id"
            class="flex items-center gap-2.5 cursor-pointer"
          >
            <input
              type="checkbox"
              :checked="localChannelIds.includes(ch.id)"
              class="rounded border-neutral-300 dark:border-neutral-600 text-neutral-900 dark:text-white"
              :disabled="!editable || saving"
              @change="toggleChannel(ch.id)"
            />
            <span class="text-sm text-neutral-700 dark:text-neutral-300">
              {{ ch.type === 'dm' ? ch.name : `#${ch.name}` }}
            </span>
          </label>
          <p v-if="agentChannels.length === 0" class="text-xs text-neutral-400 dark:text-neutral-500">
            Agent is not a member of any channels
          </p>
        </div>
        <div v-if="channelsDirty" class="flex justify-end mt-3">
          <button
            type="button"
            class="px-3 py-1.5 text-xs font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
            :disabled="!editable || saving"
            @click="saveChannelPermissions"
          >
            Save channel access
          </button>
        </div>
      </div>
    </section>

    <!-- Document Folder Access -->
    <section>
      <div class="flex items-center justify-between mb-1">
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white">Document Folder Access</h3>
        <button
          type="button"
          class="text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-200"
          @click="folderSectionOpen = !folderSectionOpen"
        >
          {{ folderSectionOpen ? 'Collapse' : 'Configure' }}
        </button>
      </div>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
        {{ localFolderIds.length === 0
          ? 'Unrestricted — agent can search all documents'
          : `Restricted to ${localFolderIds.length} folder(s)` }}
      </p>

      <div v-if="folderSectionOpen" class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 p-4">
        <div class="flex items-center gap-2 mb-3">
          <button
            type="button"
            class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
            :disabled="!editable || saving"
            @click="selectAllFolders"
          >
            Select all
          </button>
          <span class="text-neutral-300 dark:text-neutral-600">|</span>
          <button
            type="button"
            class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
            :disabled="!editable || saving"
            @click="clearFolders"
          >
            Clear (unrestricted)
          </button>
        </div>
        <div class="space-y-2 max-h-48 overflow-y-auto">
          <label
            v-for="folder in documentFolders"
            :key="folder.id"
            class="flex items-center gap-2.5 cursor-pointer"
          >
            <input
              type="checkbox"
              :checked="localFolderIds.includes(folder.id)"
              class="rounded border-neutral-300 dark:border-neutral-600 text-neutral-900 dark:text-white"
              :disabled="!editable || saving"
              @change="toggleFolder(folder.id)"
            />
            <Icon name="ph:folder" class="w-4 h-4 text-neutral-400 dark:text-neutral-500" />
            <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ folder.title }}</span>
          </label>
          <p v-if="documentFolders.length === 0" class="text-xs text-neutral-400 dark:text-neutral-500">
            No document folders found
          </p>
        </div>
        <div v-if="foldersDirty" class="flex justify-end mt-3">
          <button
            type="button"
            class="px-3 py-1.5 text-xs font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
            :disabled="!editable || saving"
            @click="saveFolderPermissions"
          >
            Save folder access
          </button>
        </div>
      </div>
    </section>

    <!-- File Access -->
    <section>
      <div class="flex items-center justify-between mb-1">
        <h3 class="text-sm font-medium text-neutral-900 dark:text-white">File Access</h3>
        <button
          type="button"
          class="text-xs text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-200"
          @click="fileFolderSectionOpen = !fileFolderSectionOpen"
        >
          {{ fileFolderSectionOpen ? 'Collapse' : 'Configure' }}
        </button>
      </div>
      <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-3">
        {{ isFileFolderUnrestricted
          ? 'Unrestricted — agent can access all file folders'
          : localFileFolderIds.length === 0
            ? 'Default — agent can only access its home folder'
            : `Access to ${localFileFolderIds.length} folder(s) + home folder` }}
      </p>

      <div v-if="fileFolderSectionOpen" class="bg-neutral-50 dark:bg-neutral-800 rounded-xl border border-neutral-200 dark:border-neutral-700 p-4">
        <!-- Unrestricted toggle -->
        <div class="flex items-center justify-between mb-3 pb-3 border-b border-neutral-200 dark:border-neutral-700">
          <div>
            <p class="text-sm font-medium text-neutral-900 dark:text-white">Unrestricted access</p>
            <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">Allow access to all file folders</p>
          </div>
          <button
            type="button"
            role="switch"
            :aria-checked="isFileFolderUnrestricted"
            aria-label="Unrestricted access to file folders"
            :class="[
              'relative inline-flex h-5 w-9 items-center rounded-full transition-colors',
              isFileFolderUnrestricted
                ? 'bg-green-500'
                : 'bg-neutral-300 dark:bg-neutral-600'
            ]"

          :disabled="!editable || saving"

          @click="toggleFileFolderUnrestricted"
          >
            <span
              :class="[
                'inline-block h-3.5 w-3.5 rounded-full bg-white transition-transform',
                isFileFolderUnrestricted ? 'translate-x-[18px]' : 'translate-x-[3px]'
              ]"
            />
          </button>
        </div>

        <!-- Folder tree (hidden when unrestricted) -->
        <template v-if="!isFileFolderUnrestricted">
          <div class="flex items-center gap-2 mb-3">
            <button
              type="button"
              class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
              :disabled="!editable || saving"
              @click="selectAllFileFolders"
            >
              Select all
            </button>
            <span class="text-neutral-300 dark:text-neutral-600">|</span>
            <button
              type="button"
              class="text-xs text-neutral-500 hover:text-neutral-700 dark:text-neutral-400 dark:hover:text-neutral-200"
              :disabled="!editable || saving"
              @click="clearFileFolders"
            >
              Clear (home folder only)
            </button>
          </div>
          <div class="space-y-2 max-h-60 overflow-y-auto">
            <label
              v-for="folder in flatFileFolders"
              :key="folder.id"
              class="flex items-center gap-2.5 cursor-pointer"
              :style="{ paddingLeft: `${folder.depth * 20}px` }"
            >
              <input
                type="checkbox"
                :checked="localFileFolderIds.includes(folder.id)"
                class="rounded border-neutral-300 dark:border-neutral-600 text-neutral-900 dark:text-white"
                :disabled="!editable || saving"
                @change="toggleFileFolder(folder.id)"
              />
              <Icon name="ph:folder" class="w-4 h-4 text-neutral-400 dark:text-neutral-500" />
              <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ folder.name }}</span>
            </label>
            <p v-if="flatFileFolders.length === 0" class="text-xs text-neutral-400 dark:text-neutral-500">
              No file folders found
            </p>
          </div>
        </template>

        <div v-if="fileFoldersDirty" class="flex justify-end mt-3">
          <button
            type="button"
            class="px-3 py-1.5 text-xs font-medium rounded-md bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
            :disabled="!editable || saving"
            @click="saveFileFolderPermissions"
          >
            Save file access
          </button>
        </div>
      </div>
    </section>

  </div>
</template>

<script setup lang="ts">
import { ref, computed, reactive, watch } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import Select from '@/components/shared/Select.vue'
import type { AgentOverview } from './queries'
import type { components } from '@/api/schema'
import { choiceOf, choices, outcome, ruleFor, toolGrants, type Choice, type Tool } from './toolRules'

type FileFolderNode = components['schemas']['AgentFileFolder']
type FlatFileFolder = { id: string; name: string; depth: number }

const props = defineProps<{
  editable: boolean
  canManage: boolean
  capabilities: Tool[]
  appGroups: AgentOverview['tool_groups']
  vfsPolicy?: AgentOverview['vfs_policy'] | null
  enabledIntegrations: string[]
  mustWaitForApproval: boolean
  channelPermissions: string[]
  folderPermissions: string[]
  fileFolderPermissions: string[]
  agentChannels: AgentOverview['channels']
  documentFolders: AgentOverview['document_folders']
  fileFolders: FileFolderNode[]
  onApprovalChange: (value: boolean) => Promise<unknown>
  onIntegrationsChange: (keys: string[]) => Promise<unknown>
  onToolGrantsChange: (grants: components['schemas']['AgentToolGrantSet']['grants']) => Promise<unknown>
  onChannelsChange: (keys: string[]) => Promise<unknown>
  onFoldersChange: (keys: string[]) => Promise<unknown>
  onFileFoldersChange: (keys: string[]) => Promise<unknown>
}>()

// Local state
const saving = ref(false)
const localMustWait = ref(props.mustWaitForApproval)
// Only the person's own changes are kept here, over the rules the server has now.
// Another admin's rule that arrives before the save is part of it.
const toolChanges = ref<Record<string, Tool['rule']>>({})
const localChannelIds = ref<string[]>([...props.channelPermissions])
const localFolderIds = ref<string[]>([...props.folderPermissions])
const localIntegrations = ref<string[]>([...props.enabledIntegrations])
const localFileFolderIds = ref<string[]>([...props.fileFolderPermissions])
const channelSectionOpen = ref(false)
const folderSectionOpen = ref(false)
const fileFolderSectionOpen = ref(false)
const expandedGroups = reactive<Record<string, boolean>>({})

// Dirty tracking
const toolsDirty = computed(() => Object.keys(toolChanges.value).length > 0)
const channelsDirty = ref(false)
const foldersDirty = ref(false)
const fileFoldersDirty = ref(false)

// File folder helpers
const isFileFolderUnrestricted = computed(() => localFileFolderIds.value.includes('*'))

const flatFileFolders = computed<FlatFileFolder[]>(() => {
  const result: FlatFileFolder[] = []
  const flatten = (nodes: FileFolderNode[], depth: number) => {
    for (const node of nodes) {
      result.push({ id: node.id, name: node.name, depth })
      if (node.children?.length) {
        flatten(node.children, depth + 1)
      }
    }
  }
  flatten(props.fileFolders, 0)
  return result
})

const isIntegrationEnabled = (name: string) => localIntegrations.value.includes(name)

interface ToolGroup {
  name: string
  description: string
  icon: string
  logo_url?: string | null
  is_integration: boolean
  tools: Tool[]
}

const tools = computed<Tool[]>(() => props.capabilities.map(tool =>
  tool.id in toolChanges.value ? { ...tool, rule: toolChanges.value[tool.id] ?? null } : tool))

// Group tools by app category
// Integration apps first, then built-in apps
const groupedTools = computed<ToolGroup[]>(() => {
  const builtIn: ToolGroup[] = []
  const integrations: ToolGroup[] = []

  for (const appGroup of props.appGroups) {
    const members = tools.value.filter(t => t.app === appGroup.name)
    if (members.length > 0) {
      const group: ToolGroup = {
        name: appGroup.name,
        description: appGroup.description,
        icon: appGroup.icon,
        logo_url: appGroup.logo_url,
        is_integration: !!appGroup.is_integration,
        tools: members,
      }
      if (appGroup.is_integration) {
        integrations.push(group)
      } else {
        builtIn.push(group)
      }
    }
  }

  // Catch any tools not in a known app group
  const knownApps = new Set(props.appGroups.map(g => g.name))
  const ungrouped = tools.value.filter(t => !knownApps.has(t.app))
  if (ungrouped.length > 0) {
    builtIn.push({
      name: 'Other tools',
      description: 'Tools without a group.',
      icon: 'ph:puzzle-piece',
      is_integration: false,
      tools: ungrouped,
    })
  }

  return [...integrations, ...builtIn]
})

const vfsRows = computed(() => props.vfsPolicy?.rows ?? [])
const vfsSummaryText = computed(() => {
  const summary = props.vfsPolicy?.summary ?? []
  return summary.length > 0 ? summary.join(' · ') : 'VFS access composes primitive VFS tools with the existing domain permissions shown above'
})

const isOpen = (group: ToolGroup) =>
  !!expandedGroups[group.name] && (!group.is_integration || isIntegrationEnabled(group.name))

const toggleGroup = (name: string) => {
  expandedGroups[name] = !expandedGroups[name]
}

// Keep draft state until the server confirms the replacement. Parent owns errors.
async function saveChange(action: () => Promise<unknown>, settled: () => void = () => {}) {
  if (saving.value) return
  saving.value = true
  try {
    await action()
    settled()
  } catch {
    // The failed draft remains available for retry.
  } finally {
    saving.value = false
  }
}

const toggleIntegration = (name: string) => {
  const keys = localIntegrations.value.includes(name)
    ? localIntegrations.value.filter(key => key !== name)
    : [...localIntegrations.value, name]
  void saveChange(() => props.onIntegrationsChange(keys), () => {
    localIntegrations.value = keys
    if (!keys.includes(name)) expandedGroups[name] = false
  })
}

// Watch for prop changes
watch(() => props.enabledIntegrations, (newIntegrations) => {
  localIntegrations.value = [...newIntegrations]
})

watch(() => props.channelPermissions, (newIds) => {
  if (!channelsDirty.value) localChannelIds.value = [...newIds]
})

watch(() => props.folderPermissions, (newIds) => {
  if (!foldersDirty.value) localFolderIds.value = [...newIds]
})

watch(() => props.fileFolderPermissions, (newIds) => {
  if (!fileFoldersDirty.value) localFileFolderIds.value = [...newIds]
})

watch(() => props.mustWaitForApproval, (newVal) => {
  localMustWait.value = newVal
})

// Tool rules
const setRule = (id: string, choice: Choice) => {
  const { [id]: _, ...others } = toolChanges.value
  const stored = props.capabilities.find(tool => tool.id === id)?.rule ?? null
  toolChanges.value = choice === choiceOf(stored) ? others : { ...others, [id]: ruleFor(choice) }
}

const ruleCount = (members: Tool[]) => {
  const count = members.filter(tool => tool.rule).length
  if (count === 0) return ''
  return count === 1 ? '1 rule' : `${count} rules`
}

const saveToolPermissions = () => {
  void saveChange(() => props.onToolGrantsChange(toolGrants(tools.value)), () => { toolChanges.value = {} })
}

// Channel toggles
const toggleChannel = (channelId: string) => {
  const idx = localChannelIds.value.indexOf(channelId)
  if (idx >= 0) {
    localChannelIds.value.splice(idx, 1)
  } else {
    localChannelIds.value.push(channelId)
  }
  channelsDirty.value = true
}

const selectAllChannels = () => {
  localChannelIds.value = props.agentChannels.map(ch => ch.id)
  channelsDirty.value = true
}

const clearChannels = () => {
  localChannelIds.value = []
  channelsDirty.value = true
}

const saveChannelPermissions = () => {
  void saveChange(() => props.onChannelsChange([...localChannelIds.value]), () => { channelsDirty.value = false })
}

// Folder toggles
const toggleFolder = (folderId: string) => {
  const idx = localFolderIds.value.indexOf(folderId)
  if (idx >= 0) {
    localFolderIds.value.splice(idx, 1)
  } else {
    localFolderIds.value.push(folderId)
  }
  foldersDirty.value = true
}

const selectAllFolders = () => {
  localFolderIds.value = props.documentFolders.map(f => f.id)
  foldersDirty.value = true
}

const clearFolders = () => {
  localFolderIds.value = []
  foldersDirty.value = true
}

const saveFolderPermissions = () => {
  void saveChange(() => props.onFoldersChange([...localFolderIds.value]), () => { foldersDirty.value = false })
}

// File folder toggles
const toggleFileFolderUnrestricted = () => {
  if (isFileFolderUnrestricted.value) {
    localFileFolderIds.value = []
  } else {
    localFileFolderIds.value = ['*']
  }
  fileFoldersDirty.value = true
}

const toggleFileFolder = (folderId: string) => {
  const idx = localFileFolderIds.value.indexOf(folderId)
  if (idx >= 0) {
    localFileFolderIds.value.splice(idx, 1)
  } else {
    // Remove wildcard if adding specific folders
    const wildIdx = localFileFolderIds.value.indexOf('*')
    if (wildIdx >= 0) localFileFolderIds.value.splice(wildIdx, 1)
    localFileFolderIds.value.push(folderId)
  }
  fileFoldersDirty.value = true
}

const selectAllFileFolders = () => {
  localFileFolderIds.value = flatFileFolders.value.map(f => f.id)
  fileFoldersDirty.value = true
}

const clearFileFolders = () => {
  localFileFolderIds.value = []
  fileFoldersDirty.value = true
}

const saveFileFolderPermissions = () => {
  void saveChange(() => props.onFileFoldersChange([...localFileFolderIds.value]), () => { fileFoldersDirty.value = false })
}

const handleMustWaitChange = () => {
  const next = !localMustWait.value
  void saveChange(() => props.onApprovalChange(next), () => { localMustWait.value = next })
}
</script>
