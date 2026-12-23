<template>
  <div class="h-full overflow-y-auto">
    <div class="max-w-4xl mx-auto p-6">
      <!-- Back button -->
      <button
        type="button"
        class="flex items-center gap-2 text-sm text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white mb-6 transition-colors"
        @click="goBack"
      >
        <Icon name="ph:arrow-left" class="w-4 h-4" />
        Back
      </button>

      <!-- Loading State -->
      <div v-if="loading" class="space-y-6">
        <SharedSkeleton custom-class="h-20 rounded-xl" />
        <div class="grid grid-cols-4 gap-3">
          <SharedSkeleton v-for="i in 4" :key="i" custom-class="h-20 rounded-lg" />
        </div>
        <SharedSkeleton custom-class="h-32 rounded-xl" />
        <SharedSkeleton custom-class="h-64 rounded-xl" />
      </div>

      <template v-else-if="task">
        <!-- Header: Title + Badges -->
        <div class="mb-6">
          <div class="flex items-center gap-2 mb-2 flex-wrap">
            <span
              :class="[
                'inline-flex items-center gap-1.5 px-2 py-0.5 text-xs font-medium rounded-full',
                typeClasses[task.type]
              ]"
            >
              <Icon :name="typeIcons[task.type]" class="w-3 h-3" />
              {{ typeLabels[task.type] }}
            </span>
            <span
              :class="[
                'inline-flex items-center gap-1.5 px-2 py-0.5 text-xs font-medium rounded-full',
                statusClasses[task.status]
              ]"
            >
              <span :class="['w-1.5 h-1.5 rounded-full', task.status === 'active' ? 'animate-pulse' : '', statusDots[task.status]]" />
              {{ statusLabels[task.status] }}
            </span>
            <span
              v-if="task.source"
              class="inline-flex items-center gap-1.5 px-2 py-0.5 text-xs font-medium rounded-full bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300"
            >
              <Icon :name="sourceIcons[task.source] || 'ph:hand'" class="w-3 h-3" />
              {{ sourceLabels[task.source] || task.source }}
            </span>
            <span
              v-if="isScriptRun"
              class="inline-flex items-center gap-1.5 px-2 py-0.5 text-xs font-medium rounded-full bg-violet-100 dark:bg-violet-900/30 text-violet-700 dark:text-violet-400"
            >
              <Icon name="ph:code" class="w-3 h-3" />
              mruby Script
            </span>
          </div>
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">
            {{ task.title }}
          </h1>
          <div class="flex items-center gap-2 mt-1">
            <code class="text-xs text-neutral-400 dark:text-neutral-500 font-mono">{{ task.id.slice(0, 8) }}</code>
            <button
              class="text-neutral-300 dark:text-neutral-600 hover:text-neutral-500 dark:hover:text-neutral-400 transition-colors"
              title="Copy full task ID"
              @click="copyToClipboard(task.id)"
            >
              <Icon :name="copiedField === 'id' ? 'ph:check' : 'ph:copy'" class="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        <!-- Summary Stats Bar: Script routine -->
        <div v-if="isScriptRun" class="grid grid-cols-2 md:grid-cols-4 gap-3 mb-6">
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Duration</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ formattedDuration }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Execution</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ result?.execution_time_ms != null ? result.execution_time_ms + 'ms' : '---' }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Memory</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ result?.memory_usage ?? '---' }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">API Calls</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ result?.tool_calls_count ?? result?.bridge_calls?.length ?? 0 }}
            </div>
          </div>
        </div>

        <!-- Summary Stats Bar: LLM tasks -->
        <div v-else class="grid grid-cols-2 md:grid-cols-5 gap-3 mb-6">
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Duration</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ formattedDuration }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Input Tokens</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ (result?.total_prompt_tokens ?? result?.prompt_tokens)?.toLocaleString() ?? '---' }}
            </div>
            <div v-if="result?.cache_read_tokens" class="text-xs text-neutral-400 mt-0.5">
              {{ result.cache_read_tokens.toLocaleString() }} cached
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Output Tokens</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ (result?.total_completion_tokens ?? result?.completion_tokens)?.toLocaleString() ?? '---' }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Tokens/sec</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ tokensPerSecond ?? '---' }}
            </div>
          </div>
          <div class="p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="text-xs text-neutral-500 dark:text-neutral-400 mb-1">Tool Calls</div>
            <div class="text-lg font-semibold text-neutral-900 dark:text-white tabular-nums font-mono">
              {{ result?.tool_calls_count || toolSteps.length }}
            </div>
          </div>
        </div>

        <!-- Tools Used Strip -->
        <div v-if="toolGroups.length" class="flex items-center gap-2 mb-6 flex-wrap">
          <span class="text-xs text-neutral-500 dark:text-neutral-400 mr-1">Tools used</span>
          <span
            v-for="group in toolGroups" :key="group.name"
            class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-medium bg-neutral-100 dark:bg-neutral-800 text-neutral-700 dark:text-neutral-300"
          >
            <Icon :name="group.icon" class="w-3.5 h-3.5" />
            {{ group.label }}
            <span v-if="group.count > 1" class="text-neutral-400">&times;{{ group.count }}</span>
          </span>
        </div>

        <!-- Error Banner -->
        <div
          v-if="task.status === 'failed' && result?.error"
          class="mb-6 p-4 rounded-lg bg-red-50 dark:bg-red-900/20 border border-red-200 dark:border-red-800"
        >
          <div class="flex items-center gap-2 mb-1">
            <Icon name="ph:warning-circle-fill" class="w-5 h-5 text-red-600 dark:text-red-400" />
            <h3 class="text-sm font-semibold text-red-800 dark:text-red-300">Task Failed</h3>
          </div>
          <p class="text-sm text-red-700 dark:text-red-400">{{ taskError }}</p>
        </div>

        <RunUndo v-if="task.run" :key="task.run.id" :run="task.run" :has-subtasks="task.subtask_count > 0" />

        <!-- Routine Banner -->
        <div
          v-if="task.source === 'routine'"
          class="mb-6 p-4 rounded-lg border bg-violet-50 dark:bg-violet-900/20 border-violet-200 dark:border-violet-800"
        >
          <div class="flex items-center gap-3">
            <Icon name="ph:lightning" class="w-5 h-5 shrink-0 text-violet-600 dark:text-violet-400" />
            <div class="flex-1 min-w-0">
              <div class="flex items-center gap-2 flex-wrap">
                <span class="text-sm font-medium text-violet-800 dark:text-violet-300">Triggered by routine</span>
                <template v-if="task.requester">
                  <span class="text-sm text-violet-600 dark:text-violet-400">·</span>
                  <span class="text-sm text-violet-600 dark:text-violet-400">created by</span>
                  <AgentAvatar :user="avatarUser(task.requester)" size="xs" :show-status="false" />
                  <span class="text-sm font-medium text-violet-700 dark:text-violet-300">{{ task.requester.name }}</span>
                </template>
              </div>
              <button
                v-if="ctx.routine_id"
                class="mt-1 text-xs text-violet-600 dark:text-violet-400 hover:underline flex items-center gap-1"
                @click="openRoutine(ctx.routine_id)"
              >
                <Icon name="ph:pencil-simple" class="w-3 h-3" />
                Edit routine
              </button>
            </div>
          </div>
        </div>

        <!-- Delegation Banner -->
        <div
          v-if="task.source === 'agent_delegation' || task.source === 'agent_ask' || task.source === 'agent_notify'"
          :class="[
            'mb-6 p-4 rounded-lg border',
            task.source === 'agent_notify'
              ? 'bg-amber-50 dark:bg-amber-900/20 border-amber-200 dark:border-amber-800'
              : 'bg-indigo-50 dark:bg-indigo-900/20 border-indigo-200 dark:border-indigo-800'
          ]"
        >
          <div class="flex items-center gap-3">
            <Icon :name="sourceIcons[task.source] || 'ph:users-three'" :class="['w-5 h-5 shrink-0', task.source === 'agent_notify' ? 'text-amber-600 dark:text-amber-400' : 'text-indigo-600 dark:text-indigo-400']" />
            <div class="flex-1 min-w-0">
              <div class="flex items-center gap-2 flex-wrap">
                <span :class="['text-sm font-medium', task.source === 'agent_notify' ? 'text-amber-800 dark:text-amber-300' : 'text-indigo-800 dark:text-indigo-300']">
                  {{ task.source === 'agent_delegation' ? 'Delegated' : task.source === 'agent_ask' ? 'Asked' : 'Notified' }} by
                </span>
                <template v-if="task.requester">
                  <AgentAvatar :user="avatarUser(task.requester)" size="xs" :show-status="false" />
                  <span :class="['text-sm font-medium', task.source === 'agent_notify' ? 'text-amber-700 dark:text-amber-300' : 'text-indigo-700 dark:text-indigo-300']">{{ task.requester.name }}</span>
                </template>
              </div>
              <button
                v-if="task.parent_task"
                :class="['mt-1 text-xs hover:underline flex items-center gap-1', task.source === 'agent_notify' ? 'text-amber-600 dark:text-amber-400' : 'text-indigo-600 dark:text-indigo-400']"
                @click="openTask(task.parent_task.id)"
              >
                <Icon name="ph:arrow-bend-up-left" class="w-3 h-3" />
                View parent task: {{ task.parent_task.title }}
              </button>
            </div>
          </div>
        </div>

        <!-- Metadata Grid -->
        <div class="grid grid-cols-2 md:grid-cols-3 gap-4 mb-6 p-4 rounded-lg bg-neutral-50 dark:bg-neutral-800/50 border border-neutral-200 dark:border-neutral-700">
          <div>
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Agent</label>
            <a v-if="task.agent" :href="agentUrl(task.agent.id)" class="flex items-center gap-2 hover:underline">
              <AgentAvatar :user="avatarUser(task.agent)" size="sm" />
              <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ task.agent.name }}</span>
            </a>
            <span v-else class="text-sm text-neutral-400">Unassigned</span>
          </div>
          <div>
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Requester</label>
            <div v-if="task.requester" class="flex items-center gap-2">
              <AgentAvatar :user="avatarUser(task.requester)" size="sm" />
              <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ task.requester.name }}</span>
            </div>
            <span v-else class="text-sm text-neutral-400">Unknown</span>
          </div>
          <div>
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Priority</label>
            <span
              :class="[
                'inline-flex items-center gap-1.5 px-2 py-1 text-sm font-medium rounded-full',
                priorityClasses[task.priority]
              ]"
            >
              <Icon :name="priorityIcons[task.priority]" class="w-3.5 h-3.5" />
              {{ task.priority }}
            </span>
          </div>
          <div v-if="ctx.routine_id">
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Routine</label>
            <button
              class="text-sm text-violet-600 dark:text-violet-400 hover:underline flex items-center gap-1"
              @click="openRoutine(ctx.routine_id)"
            >
              <Icon name="ph:lightning" class="w-3.5 h-3.5" />
              View routine
            </button>
          </div>
          <div v-if="ctx.model">
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Model</label>
            <span class="text-sm text-neutral-700 dark:text-neutral-300 font-mono">{{ ctx.model }}</span>
          </div>
          <div>
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Created</label>
            <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ formatDateTime(task.created_at) }}</span>
          </div>
          <div v-if="task.started_at">
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Started</label>
            <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ formatDateTime(task.started_at) }}</span>
          </div>
          <div v-if="task.completed_at">
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Completed</label>
            <span class="text-sm text-neutral-700 dark:text-neutral-300">{{ formatDateTime(task.completed_at) }}</span>
          </div>
          <div v-if="task.parent_task">
            <label class="block text-xs font-medium text-neutral-500 dark:text-neutral-400 mb-1">Parent Task</label>
            <button
              class="text-sm text-indigo-600 dark:text-indigo-400 hover:underline flex items-center gap-1"
              @click="openTask(task.parent_task.id)"
            >
              <Icon name="ph:arrow-bend-up-left" class="w-3.5 h-3.5" />
              {{ task.parent_task.title }}
            </button>
          </div>
        </div>

        <!-- Input: Script -->
        <div v-if="isScriptRun && task.description" class="mb-6">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-2 flex items-center gap-2">
            <Icon name="ph:code" class="w-4 h-4 text-violet-500" />
            Script
          </h3>
          <pre class="text-xs rounded-lg p-4 overflow-x-auto border max-h-64 overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax whitespace-pre-wrap break-words" v-html="highlight(task.description, 'ruby')" /></pre>
          <button
            v-if="ctx.routine_id"
            class="mt-2 flex items-center gap-1.5 text-xs text-violet-600 dark:text-violet-400 hover:underline"
            @click="openRoutine(ctx.routine_id)"
          >
            <Icon name="ph:pencil-simple" class="w-3 h-3" />
            Edit full script
          </button>
        </div>

        <!-- Input: Standard -->
        <div v-else-if="task.description" class="mb-6">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-2 flex items-center gap-2">
            <Icon name="ph:arrow-right" class="w-4 h-4 text-blue-500" />
            Input
          </h3>
          <div class="p-4 rounded-lg bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700">
            <p class="text-sm text-neutral-700 dark:text-neutral-300 whitespace-pre-wrap">{{ task.description }}</p>
          </div>
        </div>

        <!-- Execution Trace -->
        <div v-if="task.steps && task.steps.length > 0" class="mb-6">
          <ExecutionTrace :steps="task.steps" />
        </div>

        <!-- Subtasks -->
        <div v-if="task.subtasks && task.subtasks.length > 0" class="mb-6">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3 flex items-center gap-2">
            <Icon name="ph:tree-structure" class="w-4 h-4 text-indigo-500" />
            Subtasks
            <span class="text-xs text-neutral-400 font-normal">{{ task.subtasks.length }}</span>
          </h3>
          <div class="border border-neutral-200 dark:border-neutral-700 rounded-lg overflow-hidden divide-y divide-neutral-100 dark:divide-neutral-800">
            <div
              v-for="subtask in task.subtasks"
              :key="subtask.id"
              class="flex items-center gap-3 px-4 py-2.5 cursor-pointer hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors"
              @click="openTask(subtask.id)"
            >
              <span :class="['w-2 h-2 rounded-full shrink-0', statusDots[subtask.status]]" />
              <div class="flex-1 min-w-0">
                <span class="text-sm text-neutral-900 dark:text-white truncate block">{{ subtask.title }}</span>
              </div>
              <template v-if="subtask.agent">
                <AgentAvatar :user="avatarUser(subtask.agent)" size="xs" :show-status="false" />
                <span class="text-xs text-neutral-500 dark:text-neutral-400 shrink-0">{{ subtask.agent.name }}</span>
              </template>
              <span
                :class="[
                  'text-xs font-medium px-2 py-0.5 rounded-full shrink-0',
                  statusClasses[subtask.status]
                ]"
              >
                {{ statusLabels[subtask.status] }}
              </span>
            </div>
          </div>
        </div>

        <!-- Output: Script -->
        <div v-if="isScriptRun && (result?.output || result?.return_value)" class="mb-6">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-2 flex items-center gap-2">
            <Icon name="ph:terminal" class="w-4 h-4 text-green-500" />
            Output
          </h3>
          <pre v-if="result?.output" class="text-xs rounded-lg p-4 overflow-x-auto border max-h-[32rem] overflow-y-auto font-mono whitespace-pre-wrap break-words bg-white text-emerald-700 border-neutral-200 dark:bg-neutral-950 dark:text-green-400 dark:border-neutral-800">{{ result.output }}</pre>
          <div v-if="result?.return_value != null" class="mt-3">
            <span class="text-xs text-neutral-500 dark:text-neutral-400">Return value</span>
            <pre class="mt-1 text-xs rounded-lg p-4 overflow-x-auto border font-mono whitespace-pre-wrap break-words bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800">{{ typeof result.return_value === 'string' ? result.return_value : JSON.stringify(result.return_value, null, 2) }}</pre>
          </div>
        </div>

        <!-- Output: LLM response -->
        <div v-if="!isScriptRun && result?.response" class="mb-6">
          <div class="flex items-center justify-between mb-2">
            <h3 class="text-sm font-medium text-neutral-900 dark:text-white flex items-center gap-2">
              <Icon name="ph:arrow-left" class="w-4 h-4 text-green-500" />
              Output
            </h3>
            <div class="flex items-center gap-1 bg-neutral-100 dark:bg-neutral-800 rounded-md p-0.5">
              <button
                class="px-2 py-1 text-xs font-medium rounded transition-colors"
                :class="outputViewMode === 'raw' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'"
                @click="outputViewMode = 'raw'"
              >
                <Icon name="ph:code" class="w-3.5 h-3.5 inline -mt-0.5" /> Raw
              </button>
              <button
                class="px-2 py-1 text-xs font-medium rounded transition-colors"
                :class="outputViewMode === 'preview' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'"
                @click="outputViewMode = 'preview'"
              >
                <Icon name="ph:eye" class="w-3.5 h-3.5 inline -mt-0.5" /> Preview
              </button>
            </div>
          </div>
          <!-- Raw: syntax-highlighted markdown source -->
          <pre v-if="outputViewMode === 'raw'" class="text-xs rounded-lg p-4 overflow-x-auto border max-h-[32rem] overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax whitespace-pre-wrap break-words" v-html="highlight(result.response, 'markdown')" /></pre>
          <!-- Preview: rendered markdown -->
          <div v-else class="p-4 rounded-lg bg-neutral-50 dark:bg-neutral-800/50 border border-neutral-200 dark:border-neutral-700 max-h-[32rem] overflow-y-auto">
            <div class="prose prose-sm prose-neutral dark:prose-invert max-w-none" v-html="renderMarkdown(result.response)" />
          </div>
        </div>

        <!-- Context Panel (LLM tasks only) -->
        <div v-if="!isScriptRun && (ctx.system_prompt || ctx.messages?.length || ctx.tools?.length)" class="mb-6">
          <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3 flex items-center gap-2">
            <Icon name="ph:brain" class="w-4 h-4" />
            LLM Context
          </h3>
          <!-- Token Breakdown Bar -->
          <div v-if="tb" class="mb-3 p-3 rounded-lg border border-neutral-200 dark:border-neutral-700 bg-olympus-surface">
            <div class="flex items-center justify-between mb-2">
              <span class="text-xs font-medium text-neutral-500 dark:text-neutral-400">
                {{ ctx.model }} <span class="text-neutral-300 dark:text-neutral-600 mx-1">&middot;</span> {{ formatTokens(tb.context_window) }} context
              </span>
              <span class="text-xs text-neutral-400 tabular-nums font-mono">
                {{ formatTokens(tb.system_prompt.total + tb.messages.total) }} / {{ formatTokens(tb.context_window) }} used
              </span>
            </div>

            <!-- Stacked bar -->
            <div class="flex h-2.5 rounded-full overflow-hidden bg-neutral-100 dark:bg-neutral-800 mb-2">
              <div
                v-for="seg in contextBarSegments"
                :key="seg.label"
                :class="[seg.color, 'transition-all duration-300']"
                :style="{ width: Math.max(seg.pct, seg.pct > 0 ? 0.5 : 0) + '%' }"
                :title="`${seg.label}: ${formatTokens(seg.tokens)} (${seg.pct.toFixed(1)}%)`"
              />
            </div>

            <!-- Legend -->
            <div class="flex flex-wrap gap-x-4 gap-y-1 text-xs text-neutral-500 dark:text-neutral-400">
              <span v-for="seg in contextBarSegments.filter(s => s.pct > 0.1)" :key="seg.label" class="flex items-center gap-1.5">
                <span :class="[seg.color, 'w-2 h-2 rounded-full inline-block']" />
                {{ seg.label }}
                <span class="tabular-nums font-mono text-neutral-400">{{ formatTokens(seg.tokens) }} ({{ seg.pct.toFixed(1) }}%)</span>
              </span>
            </div>

            <!-- Compaction proximity -->
            <div class="mt-3 pt-2.5 border-t border-neutral-100 dark:border-neutral-800">
              <div class="flex items-center justify-between mb-1.5">
                <span class="text-xs text-neutral-500 dark:text-neutral-400">Compaction proximity</span>
                <span class="text-xs tabular-nums font-mono" :class="compactionStats.pct_used >= 90 ? 'text-red-500' : compactionStats.pct_used >= 70 ? 'text-amber-500' : 'text-green-600 dark:text-green-400'">
                  {{ compactionStats.pct_used }}% &middot; {{ formatTokens(compactionStats.remaining) }} remaining
                </span>
              </div>
              <div class="h-1.5 rounded-full overflow-hidden bg-neutral-100 dark:bg-neutral-800">
                <div
                  :class="[compactionColor, 'h-full rounded-full transition-all duration-300']"
                  :style="{ width: Math.min(compactionStats.pct_used, 100) + '%' }"
                />
              </div>
            </div>
          </div>

          <div class="border border-neutral-200 dark:border-neutral-700 rounded-lg divide-y divide-neutral-200 dark:divide-neutral-700 overflow-hidden">
            <!-- System Prompt -->
            <div v-if="ctx.system_prompt">
              <button
                class="w-full flex flex-wrap items-center gap-2 px-4 py-2.5 text-left hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors sm:flex-nowrap sm:gap-3"
                @click="toggleContext('system_prompt')"
              >
                <Icon name="ph:scroll" class="w-4 h-4 text-neutral-400 shrink-0" />
                <span class="min-w-0 flex-1 text-sm text-neutral-900 dark:text-white">System Prompt</span>
                <span class="min-w-0 text-xs text-neutral-400 tabular-nums font-mono sm:shrink-0">{{ tb ? formatTokens(tb.system_prompt.total) + ' tokens' : ctx.system_prompt.length.toLocaleString() + ' chars' }}</span>
                <Icon :name="expandedContext.has('system_prompt') ? 'ph:caret-up' : 'ph:caret-down'" class="w-4 h-4 text-neutral-400 shrink-0" />
              </button>
              <div v-if="expandedContext.has('system_prompt')" class="px-4 py-3 bg-neutral-50 dark:bg-neutral-800/30 border-t border-neutral-100 dark:border-neutral-700/50">
                <!-- Section breakdown -->
                <div v-if="sectionTokens.length" class="mb-3 space-y-1.5">
                  <div
                    v-for="section in sectionTokens"
                    :key="section.label"
                    class="flex items-center gap-2"
                  >
                    <span class="text-xs text-neutral-500 dark:text-neutral-400 w-28 shrink-0 truncate" :title="section.label">{{ section.label }}</span>
                    <div class="flex-1 h-1.5 rounded-full overflow-hidden bg-neutral-200 dark:bg-neutral-700">
                      <div
                        class="h-full rounded-full bg-indigo-400 dark:bg-indigo-500 transition-all duration-300"
                        :style="{ width: (section.tokens / maxSectionTokens * 100) + '%' }"
                      />
                    </div>
                    <span class="text-xs tabular-nums font-mono text-neutral-400 w-20 text-right shrink-0">
                      {{ section.tokens.toLocaleString() }}
                      <span class="text-neutral-300 dark:text-neutral-600">({{ tb ? Math.round(section.tokens / tb.system_prompt.total * 100) : 0 }}%)</span>
                    </span>
                  </div>
                </div>

                <div class="flex justify-end mb-2">
                  <div class="flex items-center gap-1 bg-neutral-100 dark:bg-neutral-800 rounded-md p-0.5">
                    <button
                      class="px-2 py-1 text-xs font-medium rounded transition-colors"
                      :class="systemPromptViewMode === 'raw' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'"
                      @click="systemPromptViewMode = 'raw'"
                    >
                      <Icon name="ph:code" class="w-3.5 h-3.5 inline -mt-0.5" /> Raw
                    </button>
                    <button
                      class="px-2 py-1 text-xs font-medium rounded transition-colors"
                      :class="systemPromptViewMode === 'preview' ? 'bg-white dark:bg-neutral-700 text-neutral-900 dark:text-white shadow-sm' : 'text-neutral-500 dark:text-neutral-400 hover:text-neutral-700 dark:hover:text-neutral-300'"
                      @click="systemPromptViewMode = 'preview'"
                    >
                      <Icon name="ph:eye" class="w-3.5 h-3.5 inline -mt-0.5" /> Preview
                    </button>
                  </div>
                </div>
                <pre v-if="systemPromptViewMode === 'raw'" class="text-xs rounded-md p-3 overflow-x-auto border max-h-96 overflow-y-auto bg-white text-neutral-900 border-neutral-200 dark:bg-neutral-950 dark:text-neutral-100 dark:border-neutral-800"><code class="hljs oc-syntax whitespace-pre-wrap break-words" v-html="highlight(ctx.system_prompt!, 'markdown')" /></pre>
                <div v-else class="bg-olympus-surface rounded-md p-3 overflow-x-auto border border-neutral-200 dark:border-neutral-700 max-h-96 overflow-y-auto prose prose-sm prose-neutral dark:prose-invert max-w-none" v-html="renderMarkdown(ctx.system_prompt!)" />
              </div>
            </div>

            <!-- Conversation Messages -->
            <div v-if="ctx.messages?.length">
              <button
                class="w-full flex flex-wrap items-center gap-2 px-4 py-2.5 text-left hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors sm:flex-nowrap sm:gap-3"
                @click="toggleContext('messages')"
              >
                <Icon name="ph:chat-dots" class="w-4 h-4 text-neutral-400 shrink-0" />
                <span class="min-w-0 flex-1 text-sm text-neutral-900 dark:text-white">Conversation History</span>
                <span class="min-w-0 text-xs text-neutral-400 tabular-nums font-mono sm:shrink-0">{{ ctx.messages.length }} messages{{ tb ? ' · ' + formatTokens(tb.messages.total) + ' tokens' : '' }}</span>
                <Icon :name="expandedContext.has('messages') ? 'ph:caret-up' : 'ph:caret-down'" class="w-4 h-4 text-neutral-400 shrink-0" />
              </button>
              <div v-if="expandedContext.has('messages')" class="px-4 py-3 bg-neutral-50 dark:bg-neutral-800/30 border-t border-neutral-100 dark:border-neutral-700/50 space-y-2 max-h-96 overflow-y-auto">
                <div
                  v-for="(msg, i) in ctx.messages"
                  :key="i"
                  class="flex gap-2"
                >
                  <span
                    :class="[
                      'shrink-0 text-xs font-mono font-medium px-1.5 py-0.5 rounded',
                      msg.role === 'assistant'
                        ? 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400'
                        : 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400'
                    ]"
                  >
                    {{ msg.role }}
                  </span>
                  <p class="text-xs text-neutral-700 dark:text-neutral-300 whitespace-pre-wrap break-words min-w-0">{{ msg.content }}</p>
                </div>
              </div>
            </div>

            <!-- Available Tools -->
            <div v-if="ctx.tools?.length">
              <button
                class="w-full flex flex-wrap items-center gap-2 px-4 py-2.5 text-left hover:bg-neutral-50 dark:hover:bg-neutral-800/50 transition-colors sm:flex-nowrap sm:gap-3"
                @click="toggleContext('tools')"
              >
                <Icon name="ph:wrench" class="w-4 h-4 text-neutral-400 shrink-0" />
                <span class="min-w-0 flex-1 text-sm text-neutral-900 dark:text-white">Available Tools</span>
                <span class="min-w-0 text-xs text-neutral-400 tabular-nums font-mono sm:shrink-0">{{ ctx.tools.length }} tools</span>
                <Icon :name="expandedContext.has('tools') ? 'ph:caret-up' : 'ph:caret-down'" class="w-4 h-4 text-neutral-400 shrink-0" />
              </button>
              <div v-if="expandedContext.has('tools')" class="px-4 py-3 bg-neutral-50 dark:bg-neutral-800/30 border-t border-neutral-100 dark:border-neutral-700/50">
                <div class="flex flex-wrap gap-1.5">
                  <span
                    v-for="tool in ctx.tools"
                    :key="tool"
                    class="inline-flex items-center px-2 py-1 text-xs font-mono bg-olympus-surface border border-neutral-200 dark:border-neutral-700 rounded-md text-neutral-700 dark:text-neutral-300"
                  >
                    {{ tool }}
                  </span>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- Action Buttons -->
        <div class="flex flex-wrap gap-2 items-center justify-between pt-4 border-t border-neutral-200 dark:border-neutral-700">
          <div class="flex items-center gap-2">
            <button
              v-if="backingChannelId"
              class="flex items-center gap-2 px-3 py-1.5 text-sm font-medium rounded-lg text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800"
              title="Open the chat that created this task"
              @click="goToChannel"
            >
              <Icon name="ph:chat-circle" class="w-4 h-4" />
              <span>View Chat</span>
            </button>
          </div>
          <div v-if="role !== 'viewer'" class="flex flex-wrap items-center gap-2">
            <button
              v-if="task.status === 'pending'"
              class="flex items-center gap-2 px-3 py-1.5 bg-blue-600 text-white text-sm font-medium rounded-lg hover:bg-blue-700 transition-colors"
              :disabled="transitioning"
              @click="handleTransition('start')"
            >
              <Icon name="ph:play-fill" class="w-4 h-4" />
              Start
            </button>
            <button
              v-if="task.status === 'active'"
              class="flex items-center gap-2 px-3 py-1.5 bg-amber-600 text-white text-sm font-medium rounded-lg hover:bg-amber-700 transition-colors"
              :disabled="transitioning"
              @click="handleTransition('pause')"
            >
              <Icon name="ph:pause-fill" class="w-4 h-4" />
              Pause
            </button>
            <button
              v-if="task.status === 'paused'"
              class="flex items-center gap-2 px-3 py-1.5 bg-blue-600 text-white text-sm font-medium rounded-lg hover:bg-blue-700 transition-colors"
              :disabled="transitioning"
              @click="handleTransition('resume')"
            >
              <Icon name="ph:play-fill" class="w-4 h-4" />
              Resume
            </button>
            <button
              v-if="task.status === 'active' || task.status === 'paused'"
              class="flex items-center gap-2 px-3 py-1.5 bg-green-600 text-white text-sm font-medium rounded-lg hover:bg-green-700 transition-colors"
              :disabled="transitioning"
              @click="handleTransition('complete')"
            >
              <Icon name="ph:check-bold" class="w-4 h-4" />
              Complete
            </button>
            <button
              v-if="!['completed', 'failed', 'cancelled'].includes(task.status)"
              class="flex items-center gap-2 px-3 py-1.5 text-red-600 hover:bg-red-50 dark:hover:bg-red-900/20 text-sm font-medium rounded-lg transition-colors"
              :disabled="transitioning"
              @click="handleTransition('cancel')"
            >
              <Icon name="ph:x" class="w-4 h-4" />
              Cancel
            </button>
          </div>
        </div>
      </template>

      <p v-else-if="error && !isUnavailableResource(error)"
        class="p-6 text-sm text-red-600 dark:text-red-400" role="alert">
        {{ error.message }} <button type="button" class="underline" @click="refetch()">Retry</button>
      </p>
      <!-- Not Found -->
      <div v-else class="text-center py-20">
        <Icon name="ph:briefcase" class="w-12 h-12 mx-auto text-neutral-300 dark:text-neutral-600 mb-3" />
        <h2 class="text-lg font-semibold text-neutral-900 dark:text-white mb-1">Task not found</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">The task you're looking for doesn't exist.</p>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import SharedSkeleton from '@/components/shared/Skeleton.vue'
import AgentAvatar from '@/components/shared/AgentAvatar.vue'
import { useMarkdown } from '@/composables/useMarkdown'
import { useToast } from '@/composables/useToast'
import { isUnavailableResource } from '@/api/errors'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { navigateToArea } from '@/shell/nav'
import ExecutionTrace from './components/ExecutionTrace.vue'
import RunUndo from './components/RunUndo.vue'
import { useSafeHighlight } from './useSafeHighlight'
import { useTask } from './queries'
import { useTaskTransition } from './mutations'
import { avatarUser, stepMetadata, type Task, type BridgeCall } from './types'

type TaskStatus = Task['status']
type TaskType = Task['type']
type Priority = Task['priority']

interface PromptSection {
  label: string
  chars: number
}

interface TokenBreakdown {
  context_window: number
  output_reserve: number
  system_prompt: { total: number; sections: PromptSection[] }
  messages: { total: number; count: number }
  compaction?: { threshold?: number; adjusted_tokens?: number; remaining: number; pct_used: number }
  actual_prompt_tokens?: number
  actual_completion_tokens?: number
}

interface TaskContext {
  system_prompt?: string
  messages?: { role: string; content: string }[]
  tools?: string[]
  model?: string
  provider?: string
  token_breakdown?: TokenBreakdown
  routine_id?: string
  routine_kind?: 'agent' | 'script'
}

interface TaskResult {
  execution_time_ms?: number
  memory_usage?: number | string
  tool_calls_count?: number
  total_prompt_tokens?: number
  prompt_tokens?: number
  total_completion_tokens?: number
  completion_tokens?: number
  cache_read_tokens?: number
  tokens_per_second?: number
  error?: string | { message?: string }
  output?: string
  return_value?: unknown
  response?: string
  bridge_calls?: BridgeCall[]
}

const route = useRoute()
const router = useRouter()
const taskId = computed(() => String(route.params.id))
const { role } = useCurrentWorkspace()
const { data: task, isPending: loading, error, refetch } = useTask(taskId)
const { isPending: transitioning, mutateAsync } = useTaskTransition()
const { renderMarkdown } = useMarkdown()
const { highlight } = useSafeHighlight()
const toast = useToast()
const slug = computed(() => String(route.params.ws))
const backingChannelId = computed(() => task.value?.channel_id)
const result = computed<TaskResult | null>(() => (task.value?.result as TaskResult | null) ?? null)
const taskError = computed(() => {
  const detail = result.value?.error
  return typeof detail === 'string' ? detail : detail?.message
})

// View mode toggles: 'raw' (syntax highlighted) or 'preview' (rendered markdown)
const outputViewMode = ref<'raw' | 'preview'>('raw')
const systemPromptViewMode = ref<'raw' | 'preview'>('raw')

// Context panel expand state
const expandedContext = ref(new Set<string>())

const toggleContext = (key: string) => {
  if (expandedContext.value.has(key)) {
    expandedContext.value.delete(key)
  } else {
    expandedContext.value.add(key)
  }
}

// Type styling
const typeClasses: Record<TaskType, string> = {
  ticket: 'bg-purple-100 dark:bg-purple-900/30 text-purple-700 dark:text-purple-400',
  request: 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400',
  analysis: 'bg-cyan-100 dark:bg-cyan-900/30 text-cyan-700 dark:text-cyan-400',
  content: 'bg-pink-100 dark:bg-pink-900/30 text-pink-700 dark:text-pink-400',
  research: 'bg-indigo-100 dark:bg-indigo-900/30 text-indigo-700 dark:text-indigo-400',
  custom: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
}

const typeIcons: Record<TaskType, string> = {
  ticket: 'ph:ticket',
  request: 'ph:paper-plane-tilt',
  analysis: 'ph:chart-bar',
  content: 'ph:note-pencil',
  research: 'ph:magnifying-glass',
  custom: 'ph:clipboard-text',
}

const typeLabels: Record<TaskType, string> = {
  ticket: 'Ticket',
  request: 'Request',
  analysis: 'Analysis',
  content: 'Content',
  research: 'Research',
  custom: 'Custom',
}

const statusClasses: Record<TaskStatus, string> = {
  pending: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
  active: 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400',
  paused: 'bg-amber-100 dark:bg-amber-900/30 text-amber-700 dark:text-amber-400',
  completed: 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400',
  failed: 'bg-red-100 dark:bg-red-900/30 text-red-700 dark:text-red-400',
  cancelled: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-500 dark:text-neutral-400',
}

const statusDots: Record<TaskStatus, string> = {
  pending: 'bg-neutral-400',
  active: 'bg-blue-500',
  paused: 'bg-amber-500',
  completed: 'bg-green-500',
  failed: 'bg-red-500',
  cancelled: 'bg-neutral-400',
}

const statusLabels: Record<TaskStatus, string> = {
  pending: 'Pending',
  active: 'Active',
  paused: 'Paused',
  completed: 'Completed',
  failed: 'Failed',
  cancelled: 'Cancelled',
}

const priorityClasses: Record<Priority, string> = {
  low: 'bg-neutral-100 dark:bg-neutral-700 text-neutral-600 dark:text-neutral-300',
  normal: 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400',
  high: 'bg-amber-100 dark:bg-amber-900/30 text-amber-700 dark:text-amber-400',
  urgent: 'bg-red-100 dark:bg-red-900/30 text-red-700 dark:text-red-400',
}

const priorityIcons: Record<Priority, string> = {
  low: 'ph:arrow-down',
  normal: 'ph:minus',
  high: 'ph:arrow-up',
  urgent: 'ph:warning',
}

const sourceIcons: Record<string, string> = {
  chat: 'ph:chat-circle',
  manual: 'ph:hand',
  routine: 'ph:lightning',
  agent_delegation: 'ph:users-three',
  agent_ask: 'ph:question',
  agent_notify: 'ph:megaphone',
}

const sourceLabels: Record<string, string> = {
  chat: 'Chat',
  manual: 'Manual',
  routine: 'Routine',
  agent_delegation: 'Delegated',
  agent_ask: 'Agent Ask',
  agent_notify: 'Notification',
}

// Computed
const ctx = computed<TaskContext>(() => (task.value?.context as TaskContext) ?? {})
const isScriptRun = computed(() => ctx.value.routine_kind === 'script')

const tb = computed(() => ctx.value.token_breakdown)

const formatTokens = (n: number) => {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`
  return n.toString()
}

const contextBarSegments = computed(() => {
  if (!tb.value) return []
  const total = tb.value.context_window
  if (total <= 0) return []
  const sysPct = (tb.value.system_prompt.total / total) * 100
  const msgPct = (tb.value.messages.total / total) * 100
  const reservePct = (tb.value.output_reserve / total) * 100
  const availPct = Math.max(0, 100 - sysPct - msgPct - reservePct)
  return [
    { label: 'System', tokens: tb.value.system_prompt.total, pct: sysPct, color: 'bg-indigo-500' },
    { label: 'Conversation', tokens: tb.value.messages.total, pct: msgPct, color: 'bg-blue-500' },
    { label: 'Output Reserve', tokens: tb.value.output_reserve, pct: reservePct, color: 'bg-amber-400' },
    { label: 'Available', tokens: Math.max(0, total - tb.value.system_prompt.total - tb.value.messages.total - tb.value.output_reserve), pct: availPct, color: 'bg-neutral-200 dark:bg-neutral-700' },
  ]
})

const compactionColor = computed(() => {
  const pct = compactionStats.value.pct_used
  if (pct >= 90) return 'bg-red-500'
  if (pct >= 70) return 'bg-amber-500'
  return 'bg-green-500'
})

const compactionStats = computed(() => {
  const breakdown = tb.value

  if (!breakdown) {
    return { pct_used: 0, remaining: 0 }
  }

  return breakdown.compaction ?? {
    pct_used: Math.round(((breakdown.system_prompt.total + breakdown.messages.total) / breakdown.context_window) * 100),
    remaining: Math.max(0, breakdown.context_window - breakdown.system_prompt.total - breakdown.messages.total - breakdown.output_reserve),
  }
})

// Compute per-section token allocation from char ratios
const sectionTokens = computed(() => {
  if (!tb.value?.system_prompt.sections) return []
  const totalChars = tb.value.system_prompt.sections.reduce((sum, s) => sum + s.chars, 0)
  if (totalChars <= 0) return []
  const totalTokens = tb.value.system_prompt.total
  return tb.value.system_prompt.sections
    .map(s => ({
      label: s.label,
      tokens: Math.round((s.chars / totalChars) * totalTokens),
    }))
    .filter(s => s.tokens > 0)
    .sort((a, b) => b.tokens - a.tokens)
})

const maxSectionTokens = computed(() => {
  if (!sectionTokens.value.length) return 1
  return sectionTokens.value[0].tokens
})

const toolSteps = computed(() =>
  task.value?.steps?.filter(s => stepMetadata(s)?.tool) ?? []
)

const GROUP_ICONS: Record<string, { icon: string; label: string }> = {
  docs: { icon: 'ph:file-text', label: 'Docs' },
  tables: { icon: 'ph:table', label: 'Tables' },
  chat: { icon: 'ph:chat-circle', label: 'Chat' },
  agents: { icon: 'ph:users-three', label: 'Agents' },
  lists: { icon: 'ph:kanban', label: 'Lists' },
  calendar: { icon: 'ph:calendar', label: 'Calendar' },
  memory: { icon: 'ph:brain', label: 'Memory' },
  tasks: { icon: 'ph:list-checks', label: 'Tasks' },
  routines: { icon: 'ph:lightning', label: 'Routines' },
  svg: { icon: 'ph:file-svg', label: 'SVG' },
  system: { icon: 'ph:gear', label: 'System' },
  workspace: { icon: 'ph:gear-six', label: 'Workspace' },
}

const extractGroup = (call: BridgeCall): string => {
  if (call.group) return call.group
  const parts = call.path?.split('.') ?? []
  if (parts[0] === 'integrations' && parts[1]) return parts[1]
  return parts[0] || ''
}

const capitalize = (s: string): string =>
  s.replace(/_/g, ' ').replace(/\b\w/g, c => c.toUpperCase())

const toolGroups = computed(() => {
  const groups: Record<string, { count: number; icon: string }> = {}

  // Script runs: extract from result.bridge_calls
  if (isScriptRun.value && result.value?.bridge_calls) {
    for (const call of result.value.bridge_calls) {
      const group = extractGroup(call)
      if (!group) continue
      if (!groups[group]) {
        groups[group] = { count: 0, icon: call.icon || GROUP_ICONS[group]?.icon || 'ph:wrench' }
      }
      groups[group].count++
    }
  } else {
    // LLM tasks: extract from step metadata
    for (const step of task.value?.steps ?? []) {
      for (const call of stepMetadata(step)?.code_meta?.bridge_calls ?? []) {
        const group = extractGroup(call)
        if (!group) continue
        if (!groups[group]) {
          groups[group] = { count: 0, icon: call.icon || GROUP_ICONS[group]?.icon || 'ph:wrench' }
        }
        groups[group].count++
      }
    }
  }

  return Object.entries(groups)
    .map(([name, { count, icon }]) => ({
      name,
      count,
      icon,
      label: GROUP_ICONS[name]?.label ?? capitalize(name),
    }))
    .sort((a, b) => b.count - a.count)
})

const tokensPerSecond = computed(() => {
  // Prefer backend-computed value
  const backendTps = result.value?.tokens_per_second
  if (backendTps) {
    return backendTps >= 10 ? Math.round(backendTps).toLocaleString() : backendTps.toFixed(1)
  }

  // Fallback: client-side calculation for older tasks
  const tokens = result.value?.total_completion_tokens || result.value?.completion_tokens
  if (!tokens || !task.value?.started_at) return null

  const llmStep = task.value.steps?.find(s => s.description === 'Generating response')
  const end = llmStep?.completed_at
    ? new Date(llmStep.completed_at)
    : task.value.completed_at ? new Date(task.value.completed_at) : new Date()
  const start = llmStep?.started_at
    ? new Date(llmStep.started_at)
    : new Date(task.value.started_at)

  const seconds = (end.getTime() - start.getTime()) / 1000
  if (seconds <= 0) return null
  const tps = tokens / seconds
  return tps >= 10 ? Math.round(tps).toLocaleString() : tps.toFixed(1)
})

const formattedDuration = computed(() => {
  if (!task.value?.started_at) return '---'
  const end = task.value.completed_at ? new Date(task.value.completed_at) : new Date()
  const start = new Date(task.value.started_at)
  const ms = end.getTime() - start.getTime()
  if (ms < 1000) return `${ms}ms`
  const seconds = Math.floor(ms / 1000)
  if (seconds < 60) return `${seconds}s`
  const minutes = Math.floor(seconds / 60)
  const remainingSecs = seconds % 60
  if (minutes < 60) return `${minutes}m ${remainingSecs}s`
  const hours = Math.floor(minutes / 60)
  return `${hours}h ${minutes % 60}m`
})

const formatDateTime = (date: string | null) => {
  if (!date) return ''
  const d = new Date(date)
  return d.toLocaleString('en-US', {
    month: 'short',
    day: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
    second: '2-digit',
  })
}

type Action = 'start' | 'pause' | 'resume' | 'complete' | 'cancel'
async function handleTransition(action: Action) {
  try {
    await mutateAsync({ task: taskId.value, body: { action } })
  } catch (error) {
    toast.error('Could not update task', error instanceof Error ? error.message : undefined)
  }
}

const copiedField = ref<string | null>(null)

const copyToClipboard = async (text: string, field = 'id') => {
  await navigator.clipboard.writeText(text)
  copiedField.value = field
  setTimeout(() => copiedField.value = null, 2000)
}

function goBack() {
  if (window.history.state?.back) router.back()
  else void router.push({ name: 'tasks' })
}

function openTask(id: string) {
  void router.push({ name: 'task', params: { id } })
}

function agentUrl(id: string) {
  return router.resolve({ name: 'agent', params: { ws: slug.value, id } }).href
}

function openRoutine(id: string) {
  void router.push({ name: 'routine-edit', params: { ws: slug.value, routineId: id } })
}

function goToChannel() {
  if (backingChannelId.value) navigateToArea(router, 'chat', slug.value, { channel: backingChannelId.value })
}

watch(taskId, () => {
  expandedContext.value = new Set()
  outputViewMode.value = 'raw'
  systemPromptViewMode.value = 'raw'
})
</script>
