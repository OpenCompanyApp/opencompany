<template>
  <div class="h-full overflow-hidden flex flex-col">
    <div class="max-w-5xl mx-auto w-full p-4 md:p-6 flex flex-col flex-1 min-h-0">
      <!-- Header -->
      <header class="mb-4 md:mb-6 shrink-0">
        <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">Settings</h1>
        <p class="text-sm text-neutral-500 dark:text-neutral-400 mt-1">
          Manage your organization and agent configuration
        </p>
      </header>

      <!-- Mobile Nav -->
      <div class="flex gap-1.5 overflow-x-auto pb-3 -mx-4 px-4 md:hidden shrink-0" style="-ms-overflow-style: none; scrollbar-width: none; -webkit-overflow-scrolling: touch;">
        <button
          v-for="section in sections"
          :key="'mobile-' + section.id"
          type="button"
          :class="[
            'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
            activeSection === section.id
              ? section.id === 'danger' ? 'bg-red-600 text-white' : 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
              : section.id === 'danger' ? 'bg-red-50 dark:bg-red-900/20 text-red-600 dark:text-red-400' : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400',
          ]"
          :aria-pressed="activeSection === section.id"
          @click="activeSection = section.id"
        >
          <Icon :name="section.icon" class="w-3.5 h-3.5" />
          {{ section.name }}
        </button>
      </div>

      <!-- Sidebar + Content -->
      <div class="flex flex-col md:flex-row gap-4 md:gap-6 flex-1 min-h-0">
        <!-- Desktop Sidebar -->
        <nav class="hidden md:flex w-52 shrink-0 flex-col gap-1">
          <button
            v-for="section in sections.filter(s => !bottomSections.includes(s.id))"
            :key="section.id"
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeSection === section.id
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            :aria-pressed="activeSection === section.id"
            @click="activeSection = section.id"
          >
            <Icon :name="section.icon" class="w-4 h-4" />
            {{ section.name }}
          </button>

          <!-- Divider -->
          <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />

          <!-- Debug -->
          <button
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeSection === 'debug'
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-500 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            :aria-pressed="activeSection === 'debug'"
            @click="activeSection = 'debug'"
          >
            <Icon name="ph:bug" class="w-4 h-4" />
            Debug
          </button>

          <!-- Danger Zone -->
          <button
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeSection === 'danger'
                ? 'bg-red-600 text-white'
                : 'text-red-500 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-900/20',
            ]"
            :aria-pressed="activeSection === 'danger'"
            @click="activeSection = 'danger'"
          >
            <Icon name="ph:warning" class="w-4 h-4" />
            Danger Zone
          </button>
        </nav>

        <!-- Main Content -->
        <div class="flex-1 min-w-0 overflow-y-auto">
          <!-- Loading -->
          <div v-if="loading" role="status" aria-label="Loading settings" class="flex items-center justify-center py-16">
            <Icon name="ph:spinner" class="w-6 h-6 text-neutral-400 animate-spin" />
          </div>

          <div v-else-if="!settings" class="py-8 text-center text-sm text-neutral-500 dark:text-neutral-400">
            <p role="alert">{{ error?.message ?? 'Could not load settings.' }}</p>
            <button type="button" class="mt-2 underline" @click="refetch()">Try again</button>
          </div>

          <template v-else>
            <p v-if="saveError" role="alert" class="mb-3 text-sm text-red-600 dark:text-red-400">{{ saveError }}</p>
            <OrganizationSettings
              v-if="activeSection === 'organization'"
              :initial-settings="settings.organization"
              :saving-category="saving"
              :saved-category="saved"
              @save="saveCategory"
            />

            <AgentDefaultsSettings
              v-if="activeSection === 'agents'"
              :initial-settings="settings.agents"
              :saving-category="saving"
              :saved-category="saved"
              @save="saveCategory"
            />

            <PoliciesSettings
              v-if="activeSection === 'policies'"
              :initial-policies="settings.policies.action_policies"
              :saving-category="saving"
              :saved-category="saved"
              @save="saveCategory"
            />

            <NotificationsSettings
              v-if="activeSection === 'notifications'"
              :initial-settings="settings.notifications"
              :saving-category="saving"
              :saved-category="saved"
              @save="saveCategory"
            />

            <WebAccessSettings
              v-if="activeSection === 'web'"
              :initial-web="settings.web"
              :providers="settings.web_providers"
              :saving-category="saving"
              :saved-category="saved"
              @save="saveCategory"
            />

            <StorageSettings v-if="activeSection === 'storage'" />

            <DebugSettings v-if="activeSection === 'debug'" />

            <DangerZoneSettings v-if="activeSection === 'danger'" />
          </template>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { onScopeDispose, ref } from 'vue'
import Icon from '@/components/shared/Icon.vue'
import OrganizationSettings from './OrganizationSettings.vue'
import AgentDefaultsSettings from './AgentDefaultsSettings.vue'
import PoliciesSettings from './PoliciesSettings.vue'
import NotificationsSettings from './NotificationsSettings.vue'
import WebAccessSettings from './WebAccessSettings.vue'
import StorageSettings from './StorageSettings.vue'
import DebugSettings from './DebugSettings.vue'
import DangerZoneSettings from './DangerZoneSettings.vue'
import { useWorkspaceSettings } from './queries'
import { useUpdateWorkspaceSettings } from './mutations'
import type { SettingsPatch } from './types'

const sections = [
  { id: 'organization', name: 'Organization', icon: 'ph:buildings' },
  { id: 'agents', name: 'Agent Defaults', icon: 'ph:robot' },
  { id: 'policies', name: 'Action Policies', icon: 'ph:shield-check' },
  { id: 'notifications', name: 'Notifications', icon: 'ph:bell' },
  { id: 'web', name: 'Web Access', icon: 'ph:globe' },
  { id: 'storage', name: 'Storage', icon: 'ph:hard-drives' },
  { id: 'debug', name: 'Debug', icon: 'ph:bug' },
  { id: 'danger', name: 'Danger Zone', icon: 'ph:warning' },
]

const bottomSections = ['debug', 'danger']
const activeSection = ref('organization')
const { data: settings, error, isPending: loading, refetch } = useWorkspaceSettings()
const update = useUpdateWorkspaceSettings()
const saving = ref<string | null>(null)
const saved = ref<string | null>(null)
const saveError = ref('')
let savedTimer: ReturnType<typeof setTimeout> | undefined
onScopeDispose(() => clearTimeout(savedTimer))

async function saveCategory(patch: SettingsPatch) {
  if (saving.value) return
  const category = Object.keys(patch)[0] ?? null
  saving.value = category
  saved.value = null
  saveError.value = ''
  clearTimeout(savedTimer)
  try {
    await update.mutateAsync(patch)
    saved.value = category
    savedTimer = setTimeout(() => { saved.value = null }, 2000)
  } catch (failure) {
    saveError.value = failure instanceof Error ? failure.message : 'Failed to save settings.'
  } finally {
    saving.value = null
  }
}
</script>
