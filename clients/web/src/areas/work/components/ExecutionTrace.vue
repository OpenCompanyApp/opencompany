<template>
  <div>
    <div class="flex items-center justify-between mb-3">
      <h3 class="text-sm font-medium text-neutral-900 dark:text-white flex items-center gap-2">
        <Icon name="ph:tree-structure" class="w-4 h-4" />
        Execution Trace
        <span class="text-xs text-neutral-400 font-normal">({{ steps.length }} steps)</span>
      </h3>
      <button
        v-if="steps.length > 0"
        class="flex items-center gap-1.5 text-xs text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 transition-colors"
        @click="copyTraceMarkdown"
      >
        <Icon :name="copied ? 'ph:check' : 'ph:clipboard-text'" class="w-3.5 h-3.5" />
        {{ copied ? 'Copied' : 'Copy trace' }}
      </button>
    </div>

    <div v-if="steps.length > 0" class="border border-neutral-200 dark:border-neutral-700 rounded-lg divide-y divide-neutral-200 dark:divide-neutral-700 overflow-hidden">
      <div v-for="step in traceSteps" :key="step.id">
        <!-- Step Row -->
        <button
          class="w-full flex items-center gap-3 px-4 py-2.5 text-left hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors"
          :class="{ 'cursor-default': !hasExpandableContent(step) }"
          @click="hasExpandableContent(step) && toggleStep(step.id)"
        >
          <!-- Status Icon -->
          <div
            :class="[
              'w-6 h-6 rounded-full flex items-center justify-center shrink-0',
              stepStatusClasses(step),
            ]"
          >
            <Icon :name="stepStatusIcon(step)" :class="['w-3.5 h-3.5', step.status === 'in_progress' && 'animate-spin']" />
          </div>

          <!-- Step Type Icon -->
          <Icon :name="stepTypeIcon(step)" class="w-4 h-4 text-neutral-400 shrink-0" />

          <!-- Description -->
          <span class="flex-1 text-sm text-neutral-900 dark:text-white truncate">
            {{ stepDescription(step) }}
          </span>

          <!-- Bridge call tool group icons (CodeExec only) -->
          <div v-if="stepToolGroups(step).length" class="flex items-center gap-1 shrink-0">
            <Icon
              v-for="group in stepToolGroups(step)" :key="group.name"
              :name="group.icon"
              class="w-3.5 h-3.5 text-neutral-400"
              :title="group.name"
            />
          </div>

          <!-- Duration badge -->
          <span v-if="stepDuration(step)" class="text-xs text-neutral-400 tabular-nums shrink-0 font-mono">
            {{ stepDuration(step) }}
          </span>

          <!-- Expand chevron -->
          <Icon
            v-if="hasExpandableContent(step)"
            :name="expandedSteps.has(step.id) ? 'ph:caret-up' : 'ph:caret-down'"
            class="w-4 h-4 text-neutral-400 shrink-0"
          />
        </button>

        <!-- Expandable Detail Panel -->
        <div
          v-if="expandedSteps.has(step.id) && hasExpandableContent(step)"
          class="px-4 py-3 bg-neutral-50 dark:bg-neutral-800/30 border-t border-neutral-100 dark:border-neutral-700/50 space-y-3"
        >
          <!-- Code Mode: dedicated rendering with source, output, and effect ledger -->
          <CodeExecutionDetail
            v-if="step.metadata?.tool === 'CodeExec'"
            :code="String(stepArguments(step).code ?? '')"
            :result="String(step.metadata.result ?? '')"
            :code-meta="stepCodeMeta(step)"
          />

          <!-- Generic tool rendering -->
          <template v-else>
            <!-- Tool Arguments -->
            <div v-if="step.metadata?.arguments">
              <label class="text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider mb-1.5 block">Arguments</label>
              <dl
                v-if="friendlyToolFields(step).length"
                class="mb-2 grid gap-2 rounded-md border border-neutral-200 bg-white p-3 text-xs dark:border-neutral-700 dark:bg-neutral-900"
              >
                <div v-for="field in friendlyToolFields(step)" :key="field.label" class="grid gap-1 sm:grid-cols-[8rem_1fr]">
                  <dt class="font-medium text-neutral-500 dark:text-neutral-400">{{ field.label }}</dt>
                  <dd class="min-w-0 whitespace-pre-wrap break-words text-neutral-900 dark:text-neutral-100">{{ field.value }}</dd>
                </div>
              </dl>
              <details :open="!friendlyToolFields(step).length">
                <summary class="cursor-pointer text-xs font-medium text-neutral-500 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-white">Raw</summary>
                <pre class="mt-2 text-xs rounded-md p-3 overflow-x-auto border max-h-48 overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax" v-html="highlightJson(step.metadata.arguments)" /></pre>
              </details>
            </div>

            <!-- Tool Result -->
            <div v-if="step.metadata?.result !== undefined && step.metadata?.result !== null">
              <label class="text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider mb-1.5 block">Result</label>
              <!-- JSON result -->
              <pre v-if="isJsonResult(step.metadata.result)" class="text-xs rounded-md p-3 overflow-x-auto border max-h-64 overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax whitespace-pre-wrap break-words" v-html="highlightResult(step.metadata.result)" /></pre>
              <!-- Markdown/text result with raw/preview toggle -->
              <template v-else>
                <div class="flex justify-end mb-1.5">
                  <div class="flex items-center gap-1 bg-neutral-100 dark:bg-neutral-800 rounded-md p-0.5">
                    <button
                      class="px-2 py-0.5 text-xs font-medium rounded transition-colors"
                      :class="resultViewModes[step.id] !== 'preview' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400'"
                      @click="resultViewModes[step.id] = 'raw'"
                    >Raw</button>
                    <button
                      class="px-2 py-0.5 text-xs font-medium rounded transition-colors"
                      :class="resultViewModes[step.id] === 'preview' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400'"
                      @click="resultViewModes[step.id] = 'preview'"
                    >Preview</button>
                  </div>
                </div>
                <pre v-if="resultViewModes[step.id] !== 'preview'" class="text-xs rounded-md p-3 overflow-x-auto border max-h-64 overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax whitespace-pre-wrap break-words" v-html="highlight(String(step.metadata.result), 'markdown')" /></pre>
                <div v-else class="text-xs bg-white dark:bg-neutral-900 rounded-md p-3 overflow-x-auto border border-neutral-200 dark:border-neutral-700 max-h-64 overflow-y-auto prose prose-sm prose-neutral dark:prose-invert max-w-none" v-html="renderMarkdown(String(step.metadata.result))" />
              </template>
            </div>
          </template>
        </div>
      </div>
    </div>

    <div v-else class="text-center py-8 text-sm text-neutral-400">
      No execution steps recorded
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, reactive } from 'vue'
import { stepMetadata, type TaskStep } from '../types'
import Icon from '@/components/shared/Icon.vue'
import CodeExecutionDetail from './CodeExecutionDetail.vue'
import { useSafeHighlight } from '../useSafeHighlight'
import { useMarkdown } from '@/composables/useMarkdown'
import { displayToolName } from '../toolDisplay'

const props = defineProps<{
  steps: TaskStep[]
}>()

type DisplayStep = Omit<TaskStep, 'metadata'> & { metadata: ReturnType<typeof stepMetadata> }
const traceSteps = computed<DisplayStep[]>(() => props.steps.map(step => ({ ...step, metadata: stepMetadata(step) })))
const { highlight } = useSafeHighlight()
const { renderMarkdown } = useMarkdown()

const copied = ref(false)
const expandedSteps = ref(new Set<string>())
const resultViewModes = reactive<Record<string, 'raw' | 'preview'>>({})

const stepArguments = (step: DisplayStep): Record<string, unknown> => {
  return (step.metadata?.arguments ?? {}) as Record<string, unknown>
}

const stepDescription = (step: DisplayStep) => {
  if (!step.metadata?.tool) return step.description

  return step.description.replace(
    /^Used tool:\s+\S+$/,
    `Used tool: ${displayToolName(step.metadata)}`,
  )
}

const stepCodeMeta = (step: DisplayStep) => {
  return step.metadata?.code_meta ?? null
}

const toggleStep = (id: string) => {
  if (expandedSteps.value.has(id)) {
    expandedSteps.value.delete(id)
  } else {
    expandedSteps.value.add(id)
  }
}

const copyTraceMarkdown = async () => {
  const lines: string[] = ['## Execution Trace\n']
  traceSteps.value.forEach((step, i) => {
    const dur = stepDuration(step)
    lines.push(`${i + 1}. **[${step.status}]** ${stepDescription(step)}${dur ? ` (${dur})` : ''}`)
    if (step.metadata?.arguments) {
      lines.push(`   - Arguments: \`${JSON.stringify(step.metadata.arguments)}\``)
    }
    if (step.metadata?.result != null) {
      const result = String(step.metadata.result)
      lines.push(`   - Result: \`${result.length > 500 ? result.slice(0, 500) + '...' : result}\``)
    }
    lines.push('')
  })
  await navigator.clipboard.writeText(lines.join('\n'))
  copied.value = true
  setTimeout(() => copied.value = false, 2000)
}

const hasExpandableContent = (step: DisplayStep): boolean => {
  return !!(step.metadata?.arguments || step.metadata?.result !== undefined && step.metadata?.result !== null)
}

type FriendlyField = {
  label: string
  value: string
}

const friendlyToolFields = (step: DisplayStep): FriendlyField[] => {
  const tool = step.metadata?.tool
  const args = stepArguments(step)

  if (tool === 'UpdateTask') {
    return friendlyFields(args, ['taskId', 'title', 'description'])
  }

  if (tool === 'SetTaskStatus') {
    return friendlyFields(args, ['taskId', 'status'])
  }

  if (tool === 'CreateTask' || tool === 'CreateTaskStep') {
    return friendlyFields(args, ['taskId', 'title', 'description', 'status', 'priority'])
  }

  return []
}

const friendlyFields = (args: Record<string, unknown>, keys: string[]): FriendlyField[] =>
  keys
    .filter(key => args[key] !== undefined && args[key] !== null && args[key] !== '')
    .map(key => ({
      label: key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/\b\w/g, letter => letter.toUpperCase()),
      value: typeof args[key] === 'string' ? args[key] : formatJson(args[key]),
    }))

const GROUP_ICONS: Record<string, string> = {
  docs: 'ph:file-text', tables: 'ph:table', chat: 'ph:chat-circle',
  agents: 'ph:users-three', lists: 'ph:kanban', calendar: 'ph:calendar',
  memory: 'ph:brain', tasks: 'ph:list-checks', routines: 'ph:lightning',
  svg: 'ph:file-svg', system: 'ph:gear', workspace: 'ph:gear-six',
}

const extractGroup = (call: { group?: string | null; path?: string }): string => {
  if (call.group) return call.group
  const parts = call.path?.split('.') ?? []
  if (parts[0] === 'integrations' && parts[1]) return parts[1]
  return parts[0] || ''
}

const stepToolGroups = (step: DisplayStep): Array<{ name: string; icon: string }> => {
  const calls = step.metadata?.code_meta?.bridge_calls
  if (!calls?.length) return []
  const groups: Record<string, string> = {}
  for (const call of calls) {
    const group = extractGroup(call)
    if (group && !groups[group]) {
      groups[group] = call.icon || GROUP_ICONS[group] || 'ph:wrench'
    }
  }
  return Object.entries(groups).map(([name, icon]) => ({ name, icon }))
}

const stepTypeIcon = (step: DisplayStep): string => {
  // Tool icon from backend metadata (stored when logging tool calls)
  if (step.metadata?.icon) {
    return step.metadata.icon as string
  }
  // Step type fallback
  const icons: Record<string, string> = {
    action: 'ph:lightning',
    decision: 'ph:git-branch',
    approval: 'ph:shield-check',
    sub_task: 'ph:git-fork',
    message: 'ph:chat-circle',
  }
  return icons[step.step_type] || 'ph:wrench'
}

const stepStatusIcon = (step: DisplayStep): string => {
  switch (step.status) {
    case 'completed': return 'ph:check-bold'
    case 'in_progress': return 'ph:circle-notch'
    case 'skipped': return 'ph:minus'
    default: return 'ph:clock'
  }
}

const stepStatusClasses = (step: DisplayStep): string => {
  switch (step.status) {
    case 'completed': return 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400'
    case 'in_progress': return 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400'
    case 'skipped': return 'bg-neutral-100 dark:bg-neutral-700 text-neutral-400'
    default: return 'bg-neutral-100 dark:bg-neutral-700 text-neutral-500'
  }
}

const stepDuration = (step: DisplayStep): string | null => {
  if (!step.started_at || !step.completed_at) return null
  const ms = new Date(step.completed_at).getTime() - new Date(step.started_at).getTime()
  if (ms < 1000) return `${ms}ms`
  if (ms < 60000) return `${(ms / 1000).toFixed(1)}s`
  return `${Math.floor(ms / 60000)}m ${Math.floor((ms % 60000) / 1000)}s`
}

const formatJson = (obj: unknown): string => {
  try {
    return JSON.stringify(obj, null, 2)
  } catch {
    return String(obj)
  }
}

const highlightJson = (obj: unknown): string => {
  const json = formatJson(obj)
  return highlight(json, 'json')
}

const isJsonResult = (result: unknown): boolean => {
  if (typeof result !== 'string') return true // objects/arrays are always JSON
  const trimmed = result.trim()
  if ((trimmed.startsWith('{') && trimmed.endsWith('}')) || (trimmed.startsWith('[') && trimmed.endsWith(']'))) {
    try {
      JSON.parse(trimmed)
      return true
    } catch {
      return false
    }
  }
  return false
}

const highlightResult = (result: unknown): string => {
  if (typeof result === 'string') {
    // Try to detect if it's JSON
    const trimmed = result.trim()
    if ((trimmed.startsWith('{') && trimmed.endsWith('}')) || (trimmed.startsWith('[') && trimmed.endsWith(']'))) {
      try {
        const parsed = JSON.parse(trimmed)
        return highlight(JSON.stringify(parsed, null, 2), 'json')
      } catch {
        // Not valid JSON, fall through
      }
    }
    // Plain text — shouldn't reach here since isJsonResult gates the template, but fallback
    return highlight(result, 'plaintext')
  }
  return highlight(formatJson(result), 'json')
}
</script>
