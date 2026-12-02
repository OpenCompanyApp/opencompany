<template>
  <div class="h-full flex flex-col overflow-hidden bg-neutral-50 dark:bg-[#181818]">
    <!-- Toolbar -->
    <div class="flex flex-wrap items-center justify-between min-h-10 py-1 px-3 shrink-0 border-b border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f]">
      <div class="flex items-center gap-3">
        <RouterLink
          aria-label="Back to developer tools"
          :to="{ name: 'developer-tools' }"
          class="text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 transition-colors"
        >
          <Icon name="ph:arrow-left" class="w-4 h-4" />
        </RouterLink>
        <h1 class="text-sm font-semibold text-neutral-900 dark:text-white">Code Console</h1>
        <span class="px-1.5 py-0.5 rounded text-[10px] font-medium bg-violet-100 dark:bg-violet-900/40 text-violet-600 dark:text-violet-400 leading-none">
          mruby
        </span>
        <span class="w-px h-4 bg-neutral-200 dark:bg-neutral-700" />
        <RouterLink
          :to="{ name: 'developer-tools' }"
          class="flex items-center gap-1.5 text-xs text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 transition-colors"
          title="API Reference"
        >
          <Icon name="ph:book-open" class="w-3.5 h-3.5" />
          <span class="hidden sm:inline">API Reference</span>
        </RouterLink>
      </div>

      <div class="flex items-center gap-2">
        <span class="text-xs text-neutral-400 dark:text-neutral-500 hidden sm:block">
          <kbd class="px-1 py-0.5 rounded bg-neutral-100 dark:bg-neutral-700 text-neutral-500 dark:text-neutral-400 font-mono text-[10px]">{{ metaKey }}+Enter</kbd>
        </span>
        <Button
          variant="secondary"
          size="sm"
          icon-left="ph:check-circle"
          :disabled="running || !code.trim()"
          @click="execute('validate')"
        >
          Validate
        </Button>
        <Button
          size="sm"
          :icon-left="running ? 'ph:spinner' : 'ph:play-fill'"
          :loading="running"
          :disabled="!code.trim()"
          @click="execute()"
        >
          Run
        </Button>
      </div>
    </div>

    <!-- Editor + Output splitter -->
    <SplitterGroup direction="vertical" auto-save-id="code-console" class="flex-1 min-h-0">
      <!-- Editor panel -->
      <SplitterPanel :default-size="70" :min-size="25">
        <MonacoEditor
          v-model="code"
          language="ruby"
          @ready="onEditorReady"
          @cursor-change="onCursorChange"
        />
      </SplitterPanel>

      <!-- Resize handle -->
      <SplitterResizeHandle class="group relative h-[3px] shrink-0 bg-neutral-200 dark:bg-neutral-700/60 hover:bg-blue-400 dark:hover:bg-blue-500 transition-colors data-[state=drag]:bg-blue-500 dark:data-[state=drag]:bg-blue-400" />

      <!-- Output panel -->
      <SplitterPanel :default-size="30" :min-size="10">
        <ConsoleOutput :result="lastResult" :request-error="requestError" @clear="clearOutput" />
      </SplitterPanel>
    </SplitterGroup>

    <!-- Status bar -->
    <div class="flex flex-wrap items-center min-h-6 gap-x-3 gap-y-1 px-3 py-0.5 shrink-0 border-t border-neutral-200 dark:border-neutral-700/60 bg-white dark:bg-[#1f1f1f] text-[11px] text-neutral-400 dark:text-neutral-500 whitespace-nowrap select-none">
      <span class="font-medium">Ruby / mruby</span>
      <span>No app capabilities</span>
      <span class="w-px h-3 bg-neutral-200 dark:bg-neutral-700" />
      <span>Ln {{ cursorLine }}, Col {{ cursorColumn }}</span>
      <span class="w-px h-3 bg-neutral-200 dark:bg-neutral-700" />
      <span>Spaces: 2</span>
      <div class="flex-1" />
      <template v-if="lastResult?.execution_time_ms != null">
        <span>{{ lastResult.execution_time_ms }}ms</span>
        <span class="w-px h-3 bg-neutral-200 dark:bg-neutral-700" />
      </template>
      <span :class="running ? 'text-amber-500' : (lastResult?.error || requestError) ? 'text-red-400' : 'text-emerald-500'">
        {{ running ? 'Running...' : (lastResult?.error || requestError) ? 'Error' : 'Ready' }}
      </span>
    </div>
  </div>
</template>

<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import { SplitterGroup, SplitterPanel, SplitterResizeHandle } from 'reka-ui'
import type { components } from '@/api/schema'
import Icon from '@/components/shared/Icon.vue'
import Button from '@/components/shared/Button.vue'
import MonacoEditor from '@/components/monaco/MonacoEditor.vue'
import { monaco } from '@/components/monaco/useMonaco'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import ConsoleOutput from '../components/ConsoleOutput.vue'
import { useCodeCompletions } from '../useCodeCompletions'
import { useCodeExecution } from '../mutations'

const { id } = useCurrentWorkspace()
useCodeCompletions()
const execution = useCodeExecution()
const running = execution.isPending
const code = ref('')
const cursorLine = ref(1)
const cursorColumn = ref(1)
const lastResult = ref<components['schemas']['ConsoleExecution'] | null>(null)
const requestError = ref('')
const metaKey = navigator.platform.includes('Mac') ? '⌘' : 'Ctrl'

onMounted(() => {
  // Existing documentation links can hand a snippet to the console in this tab.
  const initialCode = sessionStorage.getItem('code-console-code')
  if (initialCode) {
    code.value = initialCode
    sessionStorage.removeItem('code-console-code')
  }
})

let editorInstance: monaco.editor.IStandaloneCodeEditor | undefined

function clearOutput() {
  lastResult.value = null
  requestError.value = ''
}

// Diagnostics belong to an exact submitted source and workspace.
watch(code, () => {
  const model = editorInstance?.getModel()
  if (model) monaco.editor.setModelMarkers(model, 'mruby', [])
})
watch(id, () => {
  code.value = ''
  clearOutput()
})

function onEditorReady(editor: monaco.editor.IStandaloneCodeEditor) {
  editorInstance = editor
  editor.addAction({
    id: 'code-execute',
    label: 'Run Ruby',
    keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter],
    run: () => execute(),
  })
}

function onCursorChange(line: number, column: number) {
  cursorLine.value = line
  cursorColumn.value = column
}

async function execute(mode: 'validate' | 'execute' = 'execute') {
  const workspace = id.value
  const submittedSource = code.value
  if (!workspace || running.value || !submittedSource.trim()) return

  requestError.value = ''
  try {
    const result = await execution.mutateAsync({ workspace, body: { code: submittedSource, mode } })
    if (workspace !== id.value) return
    lastResult.value = result
    const model = editorInstance?.getModel()
    const { error } = result
    if (!model || submittedSource !== code.value) return
    const line = error?.line
    monaco.editor.setModelMarkers(model, 'mruby', error && line && line <= model.getLineCount() ? [{
      severity: monaco.MarkerSeverity.Error,
      message: `[${error.type}] ${error.message}`,
      startLineNumber: line,
      endLineNumber: line,
      startColumn: Math.max(1, (error.column ?? 0) + 1),
      endColumn: model.getLineMaxColumn(line),
    }] : [])
  } catch (error) {
    if (workspace === id.value) {
      lastResult.value = null
      requestError.value = error instanceof Error ? error.message : 'Request failed'
    }
  } finally {
    if (workspace === id.value) editorInstance?.focus()
  }
}
</script>
