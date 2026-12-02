<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AppSidebar from './AppSidebar.vue'
import CommandPalette from './CommandPalette.vue'
import Slideover from '@/components/shared/Slideover.vue'
import Icon from '@/components/shared/Icon.vue'
import WorkspaceIcon from '@/components/shared/WorkspaceIcon.vue'
import { useKeyboardShortcuts } from '@/composables/useKeyboardShortcuts'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { workspaceLanding } from '@/session/guards'
import { useWorkspaceRealtime } from '@/realtime/useWorkspaceRealtime'
import { useAgentRoster } from './useAgentRoster'
import { navigateToArea } from './nav'
import { useWorkRealtime } from '@/areas/work/useWorkRealtime'
import { SpawnAgentModal } from '@/areas/agents-people'

const route = useRoute()
const router = useRouter()
const { workspace, id, role } = useCurrentWorkspace()
const { realtime, currentPresence } = useWorkspaceRealtime(id)
useWorkRealtime(id, realtime)
const { agents, loading, loadError } = useAgentRoster(id, realtime)
const { commandPaletteOpen } = useKeyboardShortcuts()

const sidebarCollapsed = ref(false)
const mobileMenuOpen = ref(false)
const spawnOpen = ref(false)
const canSpawn = computed(() => !!role.value && role.value !== 'viewer')
watch(id, () => { spawnOpen.value = false })
function openSpawn() {
    if (!canSpawn.value) return
    mobileMenuOpen.value = false
    spawnOpen.value = true
}
watch(() => route.fullPath, () => { mobileMenuOpen.value = false })
const paletteAgents = computed(() => agents.value.map(agent => ({
    id: agent.id, name: agent.name, role: agent.agentType, status: agent.status,
})))

function openCreatedAgent(agent: { id: string }) {
    if (workspace.value) void router.push({ name: 'agent', params: { ws: workspace.value.slug, id: agent.id } })
}

function handlePaletteAction(action: string) {
    if (!workspace.value) return
    const slug = workspace.value.slug
    switch (action) {
        case 'spawn-agent': return openSpawn()
        case 'new-channel': return navigateToArea(router, 'chat', slug, { action: 'new-channel' })
        case 'new-document': return navigateToArea(router, 'docs', slug, { action: 'new' })
    }
}
</script>

<template>
  <div v-if="workspace" class="flex h-dvh overflow-hidden bg-white text-neutral-900 dark:bg-neutral-900 dark:text-white">
    <header class="md:hidden fixed inset-x-0 top-0 z-40 flex h-14 items-center justify-between border-b border-neutral-200 bg-white px-4 dark:border-neutral-800 dark:bg-neutral-900">
      <button
        type="button"
        aria-label="Open workspace navigation"
        class="-ml-2 rounded-lg p-2 hover:bg-neutral-100 dark:hover:bg-neutral-800"
        @click="mobileMenuOpen = true"
      >
        <Icon name="ph:list" class="h-6 w-6 text-neutral-700 dark:text-neutral-200" />
      </button>
      <RouterLink :to="workspaceLanding(workspace.slug)" class="flex items-center gap-2 font-semibold">
        <WorkspaceIcon :icon="workspace.icon ?? undefined" :color="workspace.color ?? undefined" size="sm" />
        {{ workspace.name }}
      </RouterLink>
      <div class="w-10" />
    </header>

    <slot name="rail">
      <AppSidebar
        v-model:collapsed="sidebarCollapsed"
        class="hidden md:flex"
        :workspace="workspace"
        :agents="agents"
        :loading="loading"
        :load-error="loadError"
        :user-status="currentPresence"
        :can-spawn="canSpawn"
        @spawn-agent="openSpawn"
      />
      <Slideover v-model:open="mobileMenuOpen" title="Workspace navigation" side="left" size="sm">
        <template #body>
          <AppSidebar
            class="-mx-6 -my-4 h-full !w-auto"
            :workspace="workspace"
            :agents="agents"
            :loading="loading"
            :load-error="loadError"
            :user-status="currentPresence"
        :can-spawn="canSpawn"
        @spawn-agent="openSpawn"
          />
        </template>
      </Slideover>
    </slot>

    <main class="min-w-0 flex-1 overflow-auto pt-14 md:pt-0">
      <slot name="main"><RouterView /></slot>
    </main>
    <RouterView v-slot="{ Component }" name="context">
      <aside v-if="Component || $slots.context" aria-label="Context" class="shrink-0 overflow-auto">
        <slot name="context"><component :is="Component" /></slot>
      </aside>
    </RouterView>

    <CommandPalette
      v-model="commandPaletteOpen"
      :agents="paletteAgents"
      :can-spawn="canSpawn"
      :show-mode-tabs="false"
      placeholder="Search commands and agents…"
      @action="handlePaletteAction"
    />
    <SpawnAgentModal
      v-if="spawnOpen"
      :key="id"
      v-model:open="spawnOpen"
      @spawn="openCreatedAgent"
    />
  </div>
</template>
