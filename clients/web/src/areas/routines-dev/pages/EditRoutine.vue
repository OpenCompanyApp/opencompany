<template>
  <div class="h-full flex flex-col overflow-hidden bg-neutral-50 dark:bg-[#181818]">
    <!-- Loading -->
    <template v-if="loading">
      <div class="flex-1 flex items-center justify-center">
        <Icon name="ph:spinner" class="w-6 h-6 text-neutral-400 animate-spin" />
      </div>
    </template>

    <div v-else-if="loadError || !routineData || routineData.kind === 'builtin'" class="p-6 text-sm">
      <p role="alert">{{ isUnavailableResource(loadError) ? 'Routine not found.' : loadError?.message ?? 'This routine cannot be edited.' }}</p>
      <Button size="sm" variant="ghost" @click="goBack">Back to routines</Button>
    </div>

    <template v-else>
      <!-- Toolbar -->
      <div class="flex flex-wrap items-center justify-between gap-y-1 py-1 md:flex-nowrap md:py-0 min-h-10 px-2 md:px-3 shrink-0 border-b border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f]">
        <div class="flex basis-full md:basis-auto items-center gap-1.5 md:gap-3 min-w-0 flex-1">
          <button
            type="button"
            class="text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 transition-colors shrink-0"
            aria-label="Back to routines"
            @click="goBack"
          >
            <Icon name="ph:arrow-left" class="w-4 h-4" />
          </button>

          <input
            v-model="form.name"
            type="text"
            class="text-sm font-semibold text-neutral-900 dark:text-white bg-transparent border-none outline-none placeholder:text-neutral-400 dark:placeholder:text-neutral-500 min-w-0 w-full md:w-48 focus:ring-0"
            aria-label="Routine name"
            placeholder="Untitled routine"
          />

          <span class="w-px h-4 bg-neutral-200 dark:bg-neutral-700 shrink-0" />

          <!-- Agent / Script toggle -->
          <div class="flex items-center gap-0.5 bg-neutral-100 dark:bg-neutral-800 rounded-md p-0.5 shrink-0">
            <button
              type="button"
              :class="[
                'px-2 py-0.5 rounded text-xs font-medium transition-colors',
                form.kind === 'agent'
                  ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm'
                  : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300',
              ]"
              @click="form.kind = 'agent'"
            >
              Agent
            </button>
            <button
              type="button"
              :class="[
                'px-2 py-0.5 rounded text-xs font-medium transition-colors',
                form.kind === 'script'
                  ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm'
                  : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300',
              ]"
              @click="form.kind = 'script'"
            >
              Script
            </button>
          </div>

          <template v-if="form.kind === 'script'">
            <span class="px-1.5 py-0.5 rounded text-[10px] font-medium bg-violet-100 dark:bg-violet-900/40 text-violet-600 dark:text-violet-400 leading-none shrink-0">
              mruby
            </span>
            <span class="w-px h-4 bg-neutral-200 dark:bg-neutral-700 shrink-0" />
            <a
              :href="developerToolsHref"
              target="_blank" rel="noopener"
              class="flex items-center gap-1.5 text-xs text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 transition-colors shrink-0"
            >
              <Icon name="ph:book-open" class="w-3.5 h-3.5" />
              <span class="hidden sm:inline">API Reference</span>
            </a>
          </template>
        </div>

        <div class="ml-auto flex items-center gap-1.5 shrink-0">
          <Button size="sm" variant="ghost" icon-left="ph:play-fill" :loading="running" :disabled="running || legacyScript" @click="handleRun">
            Run
          </Button>
          <Button size="sm" variant="primary" icon-left="ph:floppy-disk" :loading="saving" :disabled="!isValid" @click="handleSave">
            Save
          </Button>
        </div>
      </div>

      <div
        v-if="legacyScript"
        class="shrink-0 border-b border-amber-200 bg-amber-50 px-4 py-2 text-xs text-amber-800 dark:border-amber-900/60 dark:bg-amber-950/30 dark:text-amber-300"
      >
        This legacy script is disabled. Rewrite it as synchronous Ruby and save it before running it.
      </div>

      <p v-if="saveError || agentsError" role="alert" class="px-3 py-2 text-xs text-red-600 dark:text-red-400">
        {{ saveError || agentsError?.message }}
      </p>
      <!-- Main area: Editor + Sidebar -->
      <div class="flex-1 min-h-0 flex flex-col overflow-y-auto md:flex-row md:overflow-hidden">
        <!-- Editor panel -->
        <div class="min-h-60 flex-1 min-w-0 md:min-h-0">
          <MonacoEditor
            v-model="content"
            :language="form.kind === 'script' ? 'ruby' : 'markdown'"
            @cursor-change="(line: number, col: number) => { cursorLine = line; cursorColumn = col }"
          />
        </div>

        <!-- Right sidebar -->
        <div class="w-full md:w-72 shrink-0 border-t md:border-t-0 md:border-l border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f] overflow-y-auto">
          <div class="p-4 space-y-5">
            <!-- Agent -->
            <div class="space-y-1.5">
              <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider" for="routine-agent">Agent</label>
              <select
                id="routine-agent"
                v-model="form.agentId"
                class="w-full bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-3 py-2 text-sm text-neutral-900 dark:text-white focus:outline-none focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500"
              >
                <option value="" disabled>{{ agentsLoading ? 'Loading agents…' : 'Select agent…' }}</option>
                <option v-for="agent in agents ?? []" :key="agent.id" :value="agent.id">
                  {{ agent.name }}
                </option>
              </select>
            </div>

            <!-- Schedule -->
            <div class="space-y-1.5">
              <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider">Schedule</label>
              <CronBuilder v-model="form.cronExpression" :timezone="form.timezone" />
            </div>

            <!-- Timezone -->
            <div class="space-y-1.5">
              <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider">Timezone</label>
              <select
                v-model="form.timezone"
                class="w-full bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-3 py-2 text-sm text-neutral-900 dark:text-white focus:outline-none focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500"
              >
                <option v-for="tz in timezones" :key="tz" :value="tz">{{ tz }}</option>
              </select>
            </div>

            <!-- Notify policy: when the run's output is posted to the channel -->
            <div class="space-y-1.5">
              <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider">Notify</label>
              <select
                v-model="form.notify"
                class="w-full bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg px-3 py-2 text-sm text-neutral-900 dark:text-white focus:outline-none focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500"
              >
                <option value="always">Always post output</option>
                <option value="if_new">Only when output changed</option>
                <option value="on_failure">Only on failure</option>
              </select>
            </div>

            <!-- Conversation History -->
            <div class="space-y-1.5">
              <div class="flex items-center justify-between">
                <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider">History</label>
                <button
                  type="button"
                  :class="[
                    'relative inline-flex h-4 w-7 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors',
                    form.keepHistory ? 'bg-green-500' : 'bg-neutral-300 dark:bg-neutral-600',
                  ]"
                  @click="form.keepHistory = !form.keepHistory"
                >
                  <span
                    :class="[
                      'pointer-events-none inline-block h-3 w-3 transform rounded-full bg-white shadow transition',
                      form.keepHistory ? 'translate-x-3' : 'translate-x-0',
                    ]"
                  />
                </button>
              </div>
              <p class="text-[11px] text-neutral-400 dark:text-neutral-500">
                {{ form.keepHistory ? 'Keeps conversation context between runs' : 'Fresh start each run' }}
              </p>
            </div>

            <ScriptRevisionHistory v-if="form.kind === 'script'" :routine-id="routineId" @select="form.script = $event" />

            <!-- Run History -->
            <p v-if="runsError" role="alert" class="text-xs text-red-600 dark:text-red-400">{{ runsError.message }}</p>
            <template v-if="runs.length">
              <div class="border-t border-neutral-200 dark:border-neutral-700/60 -mx-4 px-4 pt-4">
                <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 uppercase tracking-wider mb-2">Recent Runs</label>
                <div class="space-y-1">
                  <button
                    v-for="run in runs.slice(0, 5)"
                    :key="run.id"
                    type="button"
                    class="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-left hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors group"
                    @click="selectedRunId = run.id"
                  >
                    <span
                      :class="[
                        'w-1.5 h-1.5 rounded-full shrink-0',
                        run.status === 'completed' ? 'bg-green-500' :
                        run.status === 'failed' ? 'bg-red-500' :
                        'bg-amber-500',
                      ]"
                    />
                    <span class="text-xs text-neutral-600 dark:text-neutral-300 truncate flex-1">
                      {{ run.status }}
                    </span>
                    <span class="text-[10px] text-neutral-400 dark:text-neutral-500 shrink-0">
                      {{ formatRelativeTime(run.created_at) }}
                    </span>
                    <Icon name="ph:caret-right" class="w-3 h-3 text-neutral-300 dark:text-neutral-600 shrink-0 opacity-0 group-hover:opacity-100 transition-opacity" />
                  </button>
                </div>
              </div>
            </template>
          </div>
        </div>
      </div>

      <!-- Status bar -->
      <div class="flex items-center h-6 px-3 shrink-0 border-t border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f] text-[11px] text-neutral-400 dark:text-neutral-500 gap-3 select-none">
        <span class="font-medium">{{ form.kind === 'script' ? 'Ruby / mruby' : 'Markdown' }}</span>
        <span class="w-px h-3 bg-neutral-200 dark:bg-neutral-700" />
        <span>Ln {{ cursorLine }}, Col {{ cursorColumn }}</span>
      </div>
    </template>

    <!-- Run detail modal -->
    <Modal v-model:open="runModalOpen" title="Run Details" size="md">
      <template v-if="selectedRun">
        <div class="space-y-4">
          <!-- Status + timing row -->
          <div class="flex items-center gap-3">
            <span
              :class="[
                'inline-flex items-center gap-1.5 px-2 py-1 rounded-full text-xs font-medium',
                selectedRun.status === 'completed' ? 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400' :
                selectedRun.status === 'failed' ? 'bg-red-100 dark:bg-red-900/30 text-red-700 dark:text-red-400' :
                'bg-amber-100 dark:bg-amber-900/30 text-amber-700 dark:text-amber-400',
              ]"
            >
              <span
                :class="[
                  'w-1.5 h-1.5 rounded-full',
                  selectedRun.status === 'completed' ? 'bg-green-500' :
                  selectedRun.status === 'failed' ? 'bg-red-500' :
                  'bg-amber-500',
                ]"
              />
              {{ selectedRun.status }}
            </span>
            <span v-if="selectedRun.run_number" class="text-xs text-neutral-400 font-mono">
              Run #{{ selectedRun.run_number }}
            </span>
          </div>

          <!-- Metadata -->
          <div class="grid grid-cols-2 gap-3 text-sm">
            <div>
              <span class="text-xs text-neutral-400 dark:text-neutral-500">Created</span>
              <p class="text-neutral-700 dark:text-neutral-200">{{ formatDateTime(selectedRun.created_at) }}</p>
            </div>
            <div>
              <span class="text-xs text-neutral-400 dark:text-neutral-500">Duration</span>
              <p class="text-neutral-700 dark:text-neutral-200">{{ formatDuration(selectedRun.started_at, selectedRun.completed_at) }}</p>
            </div>
            <div v-if="selectedRun.agent_name">
              <span class="text-xs text-neutral-400 dark:text-neutral-500">Agent</span>
              <p class="text-neutral-700 dark:text-neutral-200">{{ selectedRun.agent_name }}</p>
            </div>
          </div>

          <!-- Result -->
          <div v-if="selectedRun.result">
            <span class="text-xs text-neutral-400 dark:text-neutral-500">Result</span>
            <div class="mt-1 rounded-lg bg-neutral-50 dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-700 p-3 text-sm max-h-48 overflow-y-auto">
              <template v-if="selectedRun.result.error">
                <p class="text-red-600 dark:text-red-400 whitespace-pre-wrap">{{ selectedRun.result.error }}</p>
              </template>
              <template v-else-if="selectedRun.result.output">
                <p class="text-neutral-700 dark:text-neutral-200 whitespace-pre-wrap">{{ selectedRun.result.output }}</p>
              </template>
              <template v-else>
                <p class="text-neutral-400 italic">No output</p>
              </template>
            </div>
            <div v-if="selectedRun.result.duration_ms != null" class="mt-1.5 text-[11px] text-neutral-400">
              {{ selectedRun.result.duration_ms }}ms
            </div>
          </div>
        </div>
      </template>

      <template #footer>
        <div class="flex justify-end">
          <Button
            v-if="selectedRun"
            size="sm"
            variant="ghost"
            @click="openTask(selectedRun.id)"
          >
            View task
            <Icon name="ph:arrow-right" class="w-3.5 h-3.5 ml-1" />
          </Button>
        </div>
      </template>
    </Modal>
  </div>
</template>

<script setup lang="ts">
import { isUnavailableResource } from '@/api/errors'
import { computed, defineAsyncComponent, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import Modal from '@/components/shared/Modal.vue'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { legacyHref } from '@/shell/nav'
import CronBuilder from '../components/CronBuilder.vue'
import ScriptRevisionHistory from '../components/ScriptRevisionHistory.vue'
import { useRoutine, useRoutineAgents, useRoutineRuns, type RoutineRun } from '../queries'
import { useRoutineMutations } from '../mutations'
import { canSaveRoutine, editorForm, routineInput, standardTimezones } from '../editorForm'

const MonacoEditor = defineAsyncComponent(() => import('@/components/monaco/MonacoEditor.vue'))
const router = useRouter()
const route = useRoute()
const routineId = computed(() => String(route.params.routineId))
const { id, workspace } = useCurrentWorkspace()
const { data: routineData, isPending: loading, error: loadError } = useRoutine(id, routineId)
const { data: agents, isPending: agentsLoading, error: agentsError } = useRoutineAgents(id)
const { data: runsData, error: runsError } = useRoutineRuns(id, routineId)
const { update, run } = useRoutineMutations()
const saving = update.isPending
const running = run.isPending
const runs = computed(() => runsData.value?.data ?? [])
const saveError = ref('')
const cursorLine = ref(1)
const cursorColumn = ref(1)
const selectedRunId = ref<string>()
const selectedRun = computed<RoutineRun | undefined>(() => runs.value.find(item => item.id === selectedRunId.value))
const runModalOpen = computed({
  get: () => !!selectedRun.value,
  set: (value: boolean) => { if (!value) selectedRunId.value = undefined },
})

const form = ref(editorForm())
const legacyScript = computed(() => routineData.value?.script_requires_validation === true)
const timezones = computed(() => [...new Set([form.value.timezone, ...standardTimezones])])
const isValid = computed(() => canSaveRoutine(form.value))
const developerToolsHref = computed(() => router.resolve({
  name: 'developer-tools', params: { ws: workspace.value?.slug },
}).href)
const content = computed({
  get: () => form.value.kind === 'script' ? form.value.script : form.value.instructions,
  set: (value: string) => {
    if (form.value.kind === 'script') form.value.script = value
    else form.value.instructions = value
  },
})

// Mount one draft per routine. Refetches may update run status, but never
// replace unsaved editor text for the same workspace and routine.
let loadedScope: string | undefined
const activeScope = computed(() => `${id.value ?? ''}/${routineId.value}`)
watch([activeScope, routineData], ([scope, routine]) => {
  if (loadedScope === scope || !routine || routine.id !== routineId.value) return
  loadedScope = scope
  form.value = editorForm(routine)
  selectedRunId.value = undefined
  saveError.value = ''
}, { immediate: true })

function goBack() {
  void router.push({ name: 'routines' })
}

function openTask(task: string) {
  const slug = workspace.value?.slug
  if (!slug) return
  const path = `/w/${encodeURIComponent(slug)}/tasks/${encodeURIComponent(task)}`
  const resolved = router.resolve(path)
  if (resolved.name !== 'not-found') void router.push(path)
  else window.location.assign(legacyHref(slug, `tasks/${encodeURIComponent(task)}`))
}

function formatDateTime(date: string): string {
  return new Date(date).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
}

function formatDuration(start: string | null, end: string | null): string {
  if (!start || !end) return '—'
  const ms = new Date(end).getTime() - new Date(start).getTime()
  if (ms < 1000) return `${ms}ms`
  if (ms < 60000) return `${(ms / 1000).toFixed(1)}s`
  return `${Math.floor(ms / 60000)}m ${Math.round((ms % 60000) / 1000)}s`
}

function formatRelativeTime(value: string): string {
  const date = new Date(value)
  const minutes = Math.floor((Date.now() - date.getTime()) / 60000)
  if (minutes < 1) return 'just now'
  if (minutes < 60) return `${minutes}m ago`
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h ago`
  if (minutes < 10080) return `${Math.floor(minutes / 1440)}d ago`
  return date.toLocaleDateString()
}

async function handleRun() {
  const workspace = id.value
  const scope = activeScope.value
  if (!workspace || running.value) return
  saveError.value = ''
  try {
    await run.mutateAsync({ workspace, routine: routineId.value })
  } catch (error) {
    if (scope === activeScope.value) saveError.value = error instanceof Error ? error.message : 'Could not queue routine.'
  }
}

async function handleSave() {
  const workspace = id.value
  const scope = activeScope.value
  if (!workspace || !isValid.value || saving.value) return
  saveError.value = ''
  try {
    await update.mutateAsync({ workspace, routine: routineId.value, body: routineInput(form.value) })
    if (scope === activeScope.value) goBack()
  } catch (error) {
    if (scope === activeScope.value) saveError.value = error instanceof Error ? error.message : 'Could not save routine.'
  }
}
</script>
