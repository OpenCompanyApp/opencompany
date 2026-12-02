<template>
  <div class="h-full flex flex-col bg-white dark:bg-neutral-900">
    <!-- Header -->
    <header class="min-h-14 flex-wrap gap-y-2 py-2 px-4 md:px-6 border-b border-neutral-200 dark:border-neutral-700 flex items-center gap-4 bg-white dark:bg-neutral-900 shrink-0">
      <span class="text-lg font-semibold text-neutral-900 dark:text-white">Organization</span>

      <span v-if="!loading" class="hidden md:inline-flex items-center gap-2.5 text-xs shrink-0">
        <span class="inline-flex items-center gap-1 text-neutral-500 dark:text-neutral-400" title="Humans">
          <Icon name="ph:user" class="w-3.5 h-3.5" />{{ stats.humans }}
        </span>
        <span class="inline-flex items-center gap-1 text-blue-500 dark:text-blue-400" title="Agents">
          <Icon name="ph:robot" class="w-3.5 h-3.5" />{{ stats.agents }}
        </span>
        <span class="inline-flex items-center gap-1 text-green-500 dark:text-green-400" title="Active">
          <span class="w-1.5 h-1.5 rounded-full bg-green-500" />{{ stats.activeAgents }}
        </span>
      </span>

      <div class="ml-auto flex items-center gap-1 bg-neutral-100 dark:bg-neutral-800 rounded-lg p-0.5">
        <button
          :class="[
            'px-2.5 py-1 text-xs font-medium rounded-md transition-colors',
            viewMode === 'constellation'
              ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm'
              : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300',
          ]"
          @click="viewMode = 'constellation'"
        >
          <Icon name="ph:graph" class="w-3.5 h-3.5 inline mr-1" />
          Constellation
        </button>
        <button
          :class="[
            'px-2.5 py-1 text-xs font-medium rounded-md transition-colors',
            viewMode === 'tree'
              ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm'
              : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300',
          ]"
          @click="viewMode = 'tree'"
        >
          <Icon name="ph:tree-structure" class="w-3.5 h-3.5 inline mr-1" />
          Tree
        </button>
      </div>
    </header>

    <div :class="viewMode === 'constellation' ? 'flex-1 overflow-hidden' : 'max-w-5xl mx-auto w-full p-6'">

      <!-- Loading State -->
      <div v-if="loading" class="py-8">
        <div class="space-y-4">
          <Skeleton v-for="i in 4" :key="i" preset="avatar-text" />
        </div>
      </div>

      <div v-else-if="loadError" class="p-6 text-sm">
        <p role="alert">{{ loadError.message }}</p>
        <button type="button" class="mt-2 underline" @click="agents.refetch(); people.refetch()">Retry</button>
      </div>
      <p v-else-if="!hierarchy.length" class="p-6 text-sm text-neutral-500 dark:text-neutral-400">No team members yet.</p>

      <!-- Constellation View -->
      <div
        v-else-if="viewMode === 'constellation'"
        class="relative w-full h-full overflow-hidden"
      >
        <ConstellationView :key="topology" :nodes="hierarchy" @unavailable="viewMode = 'tree'" />
      </div>

      <!-- Tree View -->
      <div v-else class="pb-8">
        <OrgTreeNode
          v-for="node in hierarchy"
          :key="node.id"
          :node="node"
          :depth="0"
        />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import Skeleton from '@/components/shared/Skeleton.vue'
import OrgTreeNode from './TreeNode.vue'
import ConstellationView from './ConstellationView.vue'
import { useDirectory } from './queries'
import { buildHierarchy } from './hierarchy'

const { agents, people } = useDirectory()
const loading = computed(() => agents.isPending.value || people.isPending.value)
const loadError = computed(() => agents.error.value ?? people.error.value)
const viewMode = ref<'constellation' | 'tree'>('constellation')
const directory = computed(() => buildHierarchy(people.data.value ?? [], agents.data.value ?? []))
const hierarchy = computed(() => directory.value.roots)
// Status updates keep live node positions. Membership and reporting changes rebuild the graph.
const topology = computed(() => JSON.stringify(directory.value.members.map(node => [node.id, node.manager_id, node.name, node.brain, node.avatar_url])))
const stats = computed(() => {
  const members = directory.value.members
  return {
    humans: members.filter(node => node.type === 'human').length,
    agents: members.filter(node => node.type === 'agent').length,
    activeAgents: members.filter(node => node.type === 'agent' && node.status === 'working').length,
  }
})
</script>
