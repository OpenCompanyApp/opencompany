<template>
  <div class="h-full flex flex-col overflow-hidden bg-neutral-50 dark:bg-[#181818]">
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

      <div class="ml-auto flex items-center gap-2 shrink-0">
        <Button size="sm" variant="primary" :loading="saving" :disabled="!isValid" @click="handleSave">
          Create
        </Button>
      </div>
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
        </div>
      </div>
    </div>

    <!-- Status bar -->
    <div class="flex items-center h-6 px-3 shrink-0 border-t border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f] text-[11px] text-neutral-400 dark:text-neutral-500 gap-3 select-none">
      <span class="font-medium">{{ form.kind === 'script' ? 'Ruby / mruby' : 'Markdown' }}</span>
      <span class="w-px h-3 bg-neutral-200 dark:bg-neutral-700" />
      <span>Ln {{ cursorLine }}, Col {{ cursorColumn }}</span>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, defineAsyncComponent, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import { useAgentDirectory } from '@/areas/agents-people/queries'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import CronBuilder from '../components/CronBuilder.vue'
import { useRoutineMutations } from '../mutations'
import { canSaveRoutine, editorForm, routineInput, standardTimezones } from '../editorForm'

const MonacoEditor = defineAsyncComponent(() => import('@/components/monaco/MonacoEditor.vue'))
const router = useRouter()
const { id, workspace } = useCurrentWorkspace()
const { data: agents, isPending: agentsLoading, error: agentsError } = useAgentDirectory(id)
const { create } = useRoutineMutations()
const saving = create.isPending
const saveError = ref('')
const cursorLine = ref(1)
const cursorColumn = ref(1)
const form = ref(editorForm())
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

watch(id, () => {
  form.value = editorForm()
  saveError.value = ''
})

function goBack() {
  void router.push({ name: 'routines' })
}

async function handleSave() {
  const workspace = id.value
  if (!workspace || !isValid.value || saving.value) return
  saveError.value = ''
  try {
    await create.mutateAsync({ workspace, body: routineInput(form.value) })
    if (workspace === id.value) goBack()
  } catch (error) {
    if (workspace === id.value) saveError.value = error instanceof Error ? error.message : 'Could not create routine.'
  }
}
</script>
