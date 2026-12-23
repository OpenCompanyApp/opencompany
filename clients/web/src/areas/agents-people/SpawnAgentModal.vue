<template>
  <Modal
    v-model:open="isOpen"
    title="Spawn New Agent"
    description="Create a new AI agent to help with your tasks"
    icon="ph:robot"
    size="lg"
  >
    <form class="space-y-6 max-h-[60vh] overflow-y-auto pr-1" @submit.prevent="handleSpawn">
      <!-- Step Indicators -->
      <div class="flex items-center justify-center gap-2 mb-6 sticky top-0 bg-olympus-surface py-2 -mt-2 z-10">
        <button
          v-for="(stepInfo, index) in steps"
          :key="stepInfo.id"
          type="button"
          :class="[
            'flex items-center gap-2 px-3 py-1.5 rounded-full text-sm transition-colors',
            currentStep === index
              ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 font-medium'
              : index < currentStep
                ? 'text-green-600 dark:text-green-400'
                : 'text-neutral-400 dark:text-neutral-500',
          ]"
          @click="goToStep(index)"
        >
          <span
            :class="[
              'w-5 h-5 rounded-full flex items-center justify-center text-xs',
              currentStep === index
                ? 'bg-olympus-surface/20'
                : index < currentStep
                  ? 'bg-green-100 dark:bg-green-900/30'
                  : 'bg-neutral-100 dark:bg-neutral-800',
            ]"
          >
            <Icon v-if="index < currentStep" name="ph:check" class="w-3 h-3" />
            <span v-else>{{ index + 1 }}</span>
          </span>
          {{ stepInfo.label }}
        </button>
      </div>

      <!-- Step 1: Basic Info -->
      <div v-show="currentStep === 0" class="space-y-6">
        <!-- Agent Name -->
        <div class="space-y-2">
          <label class="block text-sm font-medium text-neutral-900 dark:text-white">Agent Name</label>
          <input
            v-model="agentName"
            type="text"
            placeholder="Enter a name for this agent"
            class="w-full px-4 py-2.5 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-xl text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors"
          />
        </div>

        <!-- Initial Task -->
        <div class="space-y-2">
          <label class="block text-sm font-medium text-neutral-900 dark:text-white">Initial Task (Optional)</label>
          <textarea
            v-model="initialTask"
            rows="3"
            placeholder="Describe the first task for this agent..."
            class="w-full px-4 py-2.5 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-xl text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors resize-none"
          />
        </div>

        <!-- Report To (Manager) -->
        <div v-if="isAdmin" class="space-y-2">
          <label class="block text-sm font-medium text-neutral-900 dark:text-white">Report To</label>
          <select
            v-model="managerId"
            class="w-full px-4 py-2.5 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-xl text-neutral-900 dark:text-white focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors"
          >
            <option value="">Current user (default)</option>
            <option
              v-for="user in availableManagers"
              :key="user.id"
              :value="user.id"
            >
              {{ user.name }} {{ user.type === 'agent' ? '(Agent)' : '' }}
            </option>
          </select>
          <p class="text-xs text-neutral-500 dark:text-neutral-400">
            The manager this agent reports to in the org hierarchy
          </p>
        </div>

        <!-- Ephemeral Agent Toggle -->
        <div class="flex items-center justify-between p-4 bg-neutral-50 dark:bg-neutral-800 rounded-xl">
          <div>
            <p :id="`${fieldId}-ephemeral`" class="font-medium text-neutral-900 dark:text-white">Ephemeral Agent</p>
            <p :id="`${fieldId}-ephemeral-hint`" class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">Agent forgets everything after completing a task</p>
          </div>
          <button
            type="button"
            role="switch"
            :aria-checked="isEphemeral"
            :aria-labelledby="`${fieldId}-ephemeral`"
            :aria-describedby="`${fieldId}-ephemeral-hint`"
            :class="[
              'relative w-11 h-6 rounded-full transition-colors',
              isEphemeral ? 'bg-neutral-900 dark:bg-white' : 'bg-neutral-200 dark:bg-neutral-600',
            ]"
            @click="isEphemeral = !isEphemeral"
          >
            <span
              :class="[
                'absolute top-0.5 left-0.5 w-5 h-5 bg-olympus-surface rounded-full transition-transform shadow-sm',
                isEphemeral && 'translate-x-5',
              ]"
            />
          </button>
        </div>
      </div>

      <!-- Step 2: Brain Selection -->
      <div v-show="currentStep === 1" class="space-y-6">
        <p v-if="loadingModels" role="status">Loading models…</p>
        <p v-else-if="pickerError" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ pickerError.message }}</p>
        <div v-else-if="availableBrains.length === 0" class="text-center py-8">
          <div class="w-16 h-16 rounded-full bg-amber-100 dark:bg-amber-900/30 flex items-center justify-center mx-auto mb-4">
            <Icon name="ph:warning" class="w-8 h-8 text-amber-600 dark:text-amber-400" />
          </div>
          <h3 class="text-lg font-semibold text-neutral-900 dark:text-white mb-2">No AI Models Configured</h3>
          <p class="text-sm text-neutral-500 dark:text-neutral-400 mb-4">
            You need to configure at least one AI model before creating an agent.
          </p>
          <a
            :href="integrationsUrl()"
            class="inline-flex items-center gap-2 px-4 py-2 bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg font-medium text-sm hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors"
          >
            <Icon name="ph:gear" class="w-4 h-4" />
            Configure Integrations
          </a>
        </div>

        <div v-else class="space-y-4">
          <div class="space-y-2">
            <label class="block text-sm font-medium text-neutral-900 dark:text-white">
              Select Brain <span class="text-red-500">*</span>
            </label>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              Choose the AI model that will power this agent's intelligence
            </p>
          </div>

          <div class="space-y-2">
            <button
              v-for="brain in availableBrains"
              :key="brain.id"
              type="button"
              :class="[
                'w-full p-4 rounded-xl border-2 text-left transition-all',
                selectedBrain === brain.id
                  ? 'border-neutral-900 dark:border-white bg-neutral-900/5 dark:bg-white/5'
                  : 'border-neutral-200 dark:border-neutral-700 hover:border-neutral-400 dark:hover:border-neutral-500',
              ]"
              @click="selectedBrain = brain.id"
            >
              <div class="flex items-center gap-3">
                <div
                  :class="[
                    'w-10 h-10 rounded-lg flex items-center justify-center',
                    selectedBrain === brain.id
                      ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                      : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-500',
                  ]"
                >
                  <Icon :name="brain.icon" class="w-5 h-5" />
                </div>
                <div class="flex-1">
                  <p class="font-medium text-neutral-900 dark:text-white">{{ brain.name }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">{{ brain.provider_name }}</p>
                </div>
                <Icon
                  v-if="selectedBrain === brain.id"
                  name="ph:check-circle-fill"
                  class="w-5 h-5 text-green-500"
                />
              </div>
            </button>
          </div>
        </div>
      </div>

      <!-- Step 3: Identity Files -->
      <div v-show="currentStep === 2" class="space-y-4">
        <div class="space-y-2">
          <label class="block text-sm font-medium text-neutral-900 dark:text-white">
            Identity Files
          </label>
          <p class="text-xs text-neutral-500 dark:text-neutral-400">
            Configure the agent's personality, behavior, and context. IDENTITY is required.
          </p>
        </div>

        <!-- File Tabs -->
        <div class="flex gap-1 border-b border-neutral-200 dark:border-neutral-700 overflow-x-auto pb-px -mb-px">
          <button
            v-for="file in identityFileTypes"
            :key="file.type"
            type="button"
            @click="activeIdentityFile = file.type"
            :class="[
              'px-3 py-2 text-sm whitespace-nowrap transition-colors border-b-2 -mb-px',
              activeIdentityFile === file.type
                ? 'border-neutral-900 dark:border-white text-neutral-900 dark:text-white font-medium'
                : 'border-transparent text-neutral-500 hover:text-neutral-700 dark:hover:text-neutral-300',
            ]"
          >
            {{ file.type }}
            <span v-if="file.required" class="text-red-500 ml-0.5">*</span>
            <Icon
              v-if="identityContent[file.type]?.trim()"
              name="ph:check"
              class="w-3 h-3 ml-1 text-green-500 inline"
            />
          </button>
        </div>

        <!-- File Editor -->
        <div class="space-y-2">
          <div class="flex items-center justify-between">
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              {{ getFileDescription(activeIdentityFile) }}
            </p>
            <button
              v-if="!identityContent[activeIdentityFile]?.trim()"
              type="button"
              class="flex items-center gap-1 px-2 py-1 text-xs font-medium text-neutral-600 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white bg-neutral-100 dark:bg-neutral-700 hover:bg-neutral-200 dark:hover:bg-neutral-600 rounded-md transition-colors"
              @click="fillWithTemplate(activeIdentityFile)"
            >
              <Icon name="ph:magic-wand" class="w-3 h-3" />
              Use template
            </button>
          </div>
          <textarea
            v-model="identityContent[activeIdentityFile]"
            rows="6"
            class="w-full px-4 py-3 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-xl text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:border-neutral-900 dark:focus:border-white focus:ring-1 focus:ring-neutral-900 dark:focus:ring-white outline-none transition-colors resize-none font-mono text-sm"
            :placeholder="getFilePlaceholder(activeIdentityFile)"
          />
        </div>
      </div>

    </form>

    <template #footer>
      <p v-if="failure" role="alert" class="mb-2 text-sm text-red-600 dark:text-red-400">{{ failure }}</p>
      <div class="flex items-center justify-between w-full">
        <Button
          v-if="currentStep > 0"
          variant="ghost"
          @click="currentStep--"
        >
          <Icon name="ph:arrow-left" class="w-4 h-4 mr-1" />
          Back
        </Button>
        <div v-else />

        <div class="flex items-center gap-2">
          <Button variant="ghost" @click="isOpen = false">
            Cancel
          </Button>
          <Button
            v-if="currentStep < steps.length - 1"
            variant="primary"
            :disabled="!canProceed"
            @click="currentStep++"
          >
            Next
            <Icon name="ph:arrow-right" class="w-4 h-4 ml-1" />
          </Button>
          <Button
            v-else
            variant="primary"
            :disabled="!canSpawn"
            :loading="isSpawning"
            @click="handleSpawn"
          >
            <Icon name="ph:sparkle" class="w-4 h-4 mr-1" />
            Spawn Agent
          </Button>
        </div>
      </div>
    </template>
  </Modal>
</template>

<script setup lang="ts">
import { ref, computed, watch, useId } from 'vue'
import Modal from '@/components/shared/Modal.vue'
import Button from '@/components/shared/Button.vue'
import Icon from '@/components/shared/Icon.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useAreaLinks } from './navigation'
import { useAgentModels, useDirectory, type Agent } from './queries'
import { useAgentMutations } from './mutations'
import type { components } from '@/api/schema'

const { integrationsUrl } = useAreaLinks()
const { id, isAdmin } = useCurrentWorkspace()
const fieldId = useId()
type AgentCreate = components['schemas']['AgentCreate']

const isOpen = defineModel<boolean>('open', { default: false })

const emit = defineEmits<{
  spawn: [agent: Agent]
}>()

// Steps
const steps = [
  { id: 'basic', label: 'Basic Info' },
  { id: 'brain', label: 'Brain' },
  { id: 'identity', label: 'Identity' },
]

const currentStep = ref(0)

// Basic Info
const selectedTemplate = ref<AgentCreate['agent_type']>('general')
const agentName = ref('')
const initialTask = ref('')
const isEphemeral = ref(false)
const managerId = ref('')

// Only open dialogs need the picker data. The queries remain workspace-keyed.
const { participants: availableManagers, people, agents } = useDirectory(() => isOpen.value && isAdmin.value)
const models = useAgentModels(isOpen)
const availableBrains = computed(() => models.data.value ?? [])
const selectedBrain = ref('')
const { create } = useAgentMutations()
const isSpawning = create.isPending
const failure = ref('')
// Keep the key for an unchanged draft so a retry after a lost response replays it.
let pendingIntent: { workspace: string; payload: string; key: string } | undefined
const pickerError = computed(() => models.error.value ?? people.error.value ?? agents.error.value)
const loadingModels = models.isPending

// Identity Files
const identityFileTypes = [
  { type: 'IDENTITY', required: true },
  { type: 'INSTRUCTIONS', required: false },
  { type: 'MEMORY', required: false },
]

const activeIdentityFile = ref('IDENTITY')
const identityContent = ref<Record<string, string>>({
  IDENTITY: '',
  INSTRUCTIONS: '',
  MEMORY: '',
})

const templates: { id: AgentCreate['agent_type']; name: string; icon: string; description: string }[] = [
  { id: 'general', name: 'General', icon: 'ph:robot', description: 'A flexible AI assistant for any task' },
  { id: 'writer', name: 'Writer', icon: 'ph:pen-nib', description: 'Creates content, copy, and documentation' },
  { id: 'analyst', name: 'Analyst', icon: 'ph:chart-line-up', description: 'Analyzes data and generates insights' },
  { id: 'researcher', name: 'Researcher', icon: 'ph:magnifying-glass', description: 'Finds and compiles information' },
  { id: 'creative', name: 'Creative', icon: 'ph:paint-brush', description: 'Designs visuals and creative assets' },
  { id: 'coder', name: 'Coder', icon: 'ph:code', description: 'Writes and reviews code' },
  { id: 'coordinator', name: 'Coordinator', icon: 'ph:users-three', description: 'Manages workflows and communication' },
]

watch(isOpen, (open) => {
  if (open) return
  currentStep.value = 0
  agentName.value = ''
  initialTask.value = ''
  selectedTemplate.value = 'general'
  selectedBrain.value = ''
  isEphemeral.value = false
  managerId.value = ''
  activeIdentityFile.value = 'IDENTITY'
  identityContent.value = { IDENTITY: '', INSTRUCTIONS: '', MEMORY: '' }
  failure.value = ''
  pendingIntent = undefined
})

watch([availableBrains, isOpen], ([brains, open]) => {
  if (open && !selectedBrain.value) selectedBrain.value = brains[0]?.id ?? ''
})

// Can proceed to next step
const canProceed = computed(() => {
  if (currentStep.value === 0) {
    return !!agentName.value.trim()
  }
  if (currentStep.value === 1) {
    return selectedBrain.value && availableBrains.value.length > 0
  }
  return true
})

// Can spawn the agent
const canSpawn = computed(() => {
  return (
    agentName.value.trim() &&
    selectedBrain.value &&
    identityContent.value.IDENTITY?.trim()
  )
})

const goToStep = (index: number) => {
  // Only allow going to completed steps or the next step
  if (index <= currentStep.value || (index === currentStep.value + 1 && canProceed.value)) {
    currentStep.value = index
  }
}

const fillWithTemplate = (type: string) => {
  identityContent.value[type] = getFilePlaceholder(type)
}

const getFileDescription = (type: string): string => {
  const descriptions: Record<string, string> = {
    IDENTITY: 'Personality, tone, values, and communication style',
    INSTRUCTIONS: 'Operating manual, user context, agent network, tool guidelines',
    MEMORY: 'Core knowledge (always in prompt) + index to topic/peer files',
  }
  return descriptions[type] || ''
}

const getFilePlaceholder = (type: string): string => {
  const placeholders: Record<string, string> = {
    IDENTITY: `# Identity

- **Name**: ${agentName.value || 'Agent Name'}
- **Type**: ${selectedTemplate.value}
- **Emoji**: 🤖

## Personality

Helpful, focused, and efficient.

## Core Values

- Be helpful and accurate
- Communicate clearly
- Respect user privacy
- Admit uncertainty when unsure

## Communication Style

- Use clear, professional language
- Be direct without being curt`,
    INSTRUCTIONS: `# Operating Instructions

## User Context

Information about users you work with.

## Agent Network

Other agents in the workspace and how to collaborate.

## Tool Guidelines

Best practices for available tools and integrations.`,
    MEMORY: `# Memory

## Core Knowledge

(Important persistent facts you should always remember)

## People

(Notes about users and other agents you interact with)

## Topics

(References to detailed knowledge files)`,
  }
  return placeholders[type] || ''
}

const handleSpawn = async () => {
  if (!canSpawn.value || !id.value || isSpawning.value) return
  failure.value = ''
  const body: AgentCreate = {
    name: agentName.value.trim(),
    agent_type: selectedTemplate.value,
    brain: selectedBrain.value,
    current_task: initialTask.value.trim() || undefined,
    is_ephemeral: isEphemeral.value,
    manager_id: isAdmin.value ? managerId.value || undefined : undefined,
    identity: {
      identity: identityContent.value.IDENTITY,
      instructions: identityContent.value.INSTRUCTIONS || undefined,
      memory: identityContent.value.MEMORY || undefined,
    },
  }
  const workspace = id.value
  const payload = JSON.stringify(body)
  if (pendingIntent?.workspace !== workspace || pendingIntent.payload !== payload) {
    const key = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('')
    pendingIntent = { workspace, payload, key }
  }

  try {
    const result = await create.mutateAsync({ workspace, body, replayKey: pendingIntent.key })
    emit('spawn', result)
    isOpen.value = false
  } catch (error) {
    failure.value = error instanceof Error ? error.message : 'Unable to create the agent.'
  }
}
</script>
