<template>
  <nav
    :class="[
      'flex-1 overflow-y-auto scrollbar-thin scrollbar-thumb-neutral-300 scrollbar-track-transparent',
      collapsed ? 'px-2 py-2' : 'px-2 py-1'
    ]"
  >
    <!-- Agent Work Items -->
    <div class="space-y-0.5">
      <NavLink :slug="slug" v-for="item in agentWorkItems" :key="item.id" :item="item" :collapsed="collapsed" />
    </div>

    <!-- Separator -->
    <div class="my-2.5 mx-3 border-t border-neutral-200 dark:border-neutral-800" />

    <!-- Office Items -->
    <div class="space-y-0.5">
      <NavLink :slug="slug" v-for="item in officeItems" :key="item.id" :item="item" :collapsed="collapsed" />
    </div>

    <!-- Agents Section (collapsible) -->
    <CollapsibleRoot v-model:open="agentsSectionOpen" class="mt-3 mb-3">
      <div v-if="!collapsed" class="flex items-center gap-1 px-3">
        <CollapsibleTrigger
          class="flex-1 flex items-center gap-2 py-1.5 text-xs font-medium text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-200 transition-colors duration-150"
        >
          <Icon
            name="ph:caret-down"
            :class="[
              'w-3 h-3 transition-transform duration-150',
              !agentsSectionOpen && '-rotate-90'
            ]"
          />
          <span>Agents</span>
        </CollapsibleTrigger>
        <button
          v-if="canSpawn"
          type="button"
          aria-label="Spawn new agent"
          @click="$emit('spawnAgent')"
          class="p-1 rounded-md text-neutral-400 dark:text-neutral-500 hover:text-neutral-700 dark:hover:text-neutral-200 hover:bg-neutral-200 dark:hover:bg-neutral-800 transition-colors duration-150"
          title="Spawn new agent"
        >
          <Icon name="ph:plus" class="w-3.5 h-3.5" />
        </button>
      </div>

      <CollapsibleContent>
        <div class="mt-1 space-y-0.5">
          <template v-if="loading">
            <div
              v-for="i in 3"
              :key="i"
              class="flex items-center gap-2 px-3 py-1.5 animate-pulse"
            >
              <div class="w-6 h-6 rounded-full bg-neutral-200 dark:bg-neutral-800" />
              <div class="h-3 w-20 bg-neutral-200 dark:bg-neutral-800 rounded" />
            </div>
          </template>
          <p v-else-if="loadError && !collapsed" class="px-3 py-1.5 text-xs text-neutral-500" role="status">Could not load agents.</p>
          <template v-else>
            <RouterLink
              v-for="agent in agents"
              :key="agent.id"
              :to="agentUrl(agent.id)"
              active-class="bg-neutral-200 dark:bg-neutral-800 text-neutral-900 dark:text-white"
              :aria-label="`${agent.name}, ${agent.status ?? 'unknown'}`"
              :class="[
                'w-full flex items-center gap-2 px-3 py-1.5 rounded-lg transition-colors duration-150 text-left outline-none',
                'text-neutral-600 dark:text-neutral-300 hover:bg-neutral-200 dark:hover:bg-neutral-800 hover:text-neutral-900 dark:hover:text-white',
                collapsed && 'justify-center',
                'focus-visible:ring-1 focus-visible:ring-neutral-400',
              ]"
            >
              <AgentAvatar :user="agent" size="xs" :show-status="true" :show-tooltip="false" />
              <div v-if="!collapsed" class="flex-1 min-w-0">
                <span class="text-sm truncate block leading-tight">{{ agent.name }}</span>
                <span v-if="agent.agentType" class="text-[11px] text-neutral-400 dark:text-neutral-500 truncate block leading-tight">{{ agent.agentType }}</span>
              </div>
            </RouterLink>
          </template>
        </div>
      </CollapsibleContent>
    </CollapsibleRoot>
  </nav>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { CollapsibleRoot, CollapsibleTrigger, CollapsibleContent } from 'reka-ui'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import Icon from '@/components/shared/Icon.vue'
import type { User } from '@/types'
import NavLink from './NavLink.vue'
import { nav } from './nav'

const props = defineProps<{ slug: string; collapsed?: boolean; loading?: boolean; agents: User[]; loadError?: boolean; canSpawn: boolean }>()
defineEmits<{ spawnAgent: [] }>()
const agentsSectionOpen = ref(localStorage.getItem('sidebar-agents-open') !== 'false')

watch(agentsSectionOpen, value => localStorage.setItem('sidebar-agents-open', String(value)))

const agentWorkItems = computed(() => nav.filter(item => item.section === 'agent-work' && !item.adminOnly))
const officeItems = computed(() => nav.filter(item => item.section === 'office' && !item.adminOnly))
const agentUrl = (id: string) => ({ name: 'agent', params: { ws: props.slug, id } })
</script>

<style scoped>
/* Custom scrollbar */
.scrollbar-thin::-webkit-scrollbar {
  width: 4px;
}

.scrollbar-thin::-webkit-scrollbar-track {
  background: transparent;
}

.scrollbar-thin::-webkit-scrollbar-thumb {
  background-color: rgb(163 163 163 / 0.5);
  border-radius: 4px;
}

.scrollbar-thin::-webkit-scrollbar-thumb:hover {
  background-color: rgb(163 163 163 / 0.8);
}
</style>
