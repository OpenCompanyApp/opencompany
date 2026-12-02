<template>
  <main class="min-h-screen bg-[var(--tg-bg)] text-[var(--tg-text)]">
    <div class="mx-auto flex min-h-screen w-full max-w-md flex-col">
      <header class="sticky top-0 z-10 border-b border-[var(--tg-border)] bg-[var(--tg-bg)]/95 px-4 py-3 backdrop-blur">
        <div class="flex items-center justify-between gap-3">
          <div class="min-w-0">
            <h1 class="truncate text-base font-semibold">OpenCompany</h1>
            <p class="truncate text-xs text-[var(--tg-muted)]">{{ workspaceLabel }}</p>
          </div>
          <span
            class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px] font-medium"
            :class="session ? 'text-emerald-600 dark:text-emerald-400' : 'text-[var(--tg-muted)]'"
          >
            {{ session ? 'Linked' : 'Telegram' }}
          </span>
        </div>
      </header>

      <section v-if="!telegramInitData" class="flex flex-1 flex-col justify-center gap-2 px-4 py-8">
        <p class="text-sm font-medium">Open from Telegram</p>
        <p class="text-sm text-[var(--tg-muted)]">This panel needs signed Telegram launch data.</p>
      </section>

      <section v-else-if="missingWorkspace" class="flex flex-1 flex-col justify-center gap-3 px-4 py-8">
        <p class="text-sm font-medium">Choose workspace</p>
        <div v-if="workspaceLoading" class="space-y-2">
          <div class="h-12 animate-pulse rounded-md bg-[var(--tg-section)]" />
          <div class="h-12 animate-pulse rounded-md bg-[var(--tg-section)]" />
        </div>
        <div v-else-if="workspaceOptions.length" class="space-y-2">
          <button
            v-for="workspace in workspaceOptions"
            :key="workspace.id"
            type="button"
            class="w-full rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3 text-left"
            @click="chooseWorkspace(workspace.id)"
          >
            <div class="truncate text-sm font-medium">{{ workspace.name }}</div>
            <div class="mt-1 truncate text-xs text-[var(--tg-muted)]">{{ workspace.role || 'member' }}{{ workspace.bot_username ? ` · @${workspace.bot_username}` : '' }}</div>
          </button>
        </div>
        <p v-if="error" class="rounded-md border border-red-300 bg-red-50 p-3 text-sm text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300">{{ error }}</p>
        <input
          v-model="workspaceInput"
          type="text"
          placeholder="Workspace ID"
          class="h-10 rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] px-3 text-sm outline-none focus:border-[var(--tg-accent)]"
        />
        <button class="h-10 rounded-md bg-[var(--tg-accent)] px-3 text-sm font-medium text-white" type="button" @click="useWorkspaceInput">
          Continue
        </button>
      </section>

      <section v-else class="flex min-h-0 flex-1 flex-col">
        <nav class="scrollbar-none flex gap-1 overflow-x-auto border-b border-[var(--tg-border)] px-3 py-2">
          <button
            v-for="item in visiblePanels"
            :key="item"
            type="button"
            class="h-8 shrink-0 rounded-md px-3 text-xs font-medium capitalize"
            :class="activePanel === item ? 'bg-[var(--tg-accent)] text-white' : 'bg-[var(--tg-section)] text-[var(--tg-muted)]'"
            @click="selectPanel(item)"
          >
            {{ panelLabel(item) }}
          </button>
        </nav>

        <div class="min-h-0 flex-1 overflow-y-auto px-4 py-4">
          <div v-if="loading" class="space-y-2">
            <div class="h-10 animate-pulse rounded-md bg-[var(--tg-section)]" />
            <div class="h-24 animate-pulse rounded-md bg-[var(--tg-section)]" />
            <div class="h-24 animate-pulse rounded-md bg-[var(--tg-section)]" />
          </div>

          <div v-else-if="error && !panelData" role="alert" class="rounded-md border border-red-300 bg-red-50 p-3 text-sm text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300">
            {{ error }}
          </div>

          <p v-if="error && panelData && !loading" role="alert" class="mb-3 rounded-md border border-red-300 bg-red-50 p-3 text-sm text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300">{{ error }}</p>

          <div v-if="!loading && panelData?.type === 'settings'" class="space-y-4">
            <section class="space-y-2">
              <div class="flex items-center justify-between">
                <h2 class="text-sm font-semibold">Settings</h2>
                <span class="rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px]">{{ panelData.health_status || 'unknown' }}</span>
              </div>
              <div class="grid grid-cols-2 gap-2 text-xs">
                <Metric label="Receipts 24h" :value="panelData.operations?.receipts_24h ?? 0" />
                <Metric label="Failed sends" :value="panelData.operations?.failed_deliveries_24h ?? 0" />
                <Metric label="Lanes" :value="panelData.conversations ?? 0" />
                <Metric label="Linked" :value="panelData.linked_identities_count ?? 0" />
              </div>
            </section>

            <section v-if="panelData.diagnostics?.length" class="space-y-2">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Diagnostics</h3>
              <div v-for="diagnostic in panelData.diagnostics" :key="diagnostic.code" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3 text-xs">
                <div class="font-medium">{{ diagnostic.code }}</div>
                <div class="mt-1 text-[var(--tg-muted)]">{{ diagnostic.message }}</div>
              </div>
            </section>

            <section v-if="linkedTelegramIdentities.length" class="space-y-3">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Linked identities</h3>
              <div v-for="identity in linkedTelegramIdentities" :key="identity.id" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="flex items-start justify-between gap-3">
                  <div class="min-w-0">
                    <div class="truncate text-sm font-medium">{{ identity.display_name || identity.user?.name || identity.telegram_user_id }}</div>
                    <div class="mt-1 truncate text-xs text-[var(--tg-muted)]">
                      {{ identity.user?.name || 'Unknown user' }} · {{ identity.user?.role || 'member' }} · {{ identity.telegram_user_id }}
                    </div>
                  </div>
                  <button
                    v-if="identity.can_revoke"
                    type="button"
                    class="h-8 shrink-0 rounded-md border border-red-300 bg-red-50 px-3 text-xs font-medium text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300"
                    :disabled="actionLoading"
                    @click="revokeTelegramIdentity(identity.id)"
                  >
                    Revoke
                  </button>
                  <span v-else class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px] text-[var(--tg-muted)]">Current</span>
                </div>
              </div>
            </section>

            <section class="space-y-3">
              <div class="flex items-center justify-between gap-3">
                <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Repair</h3>
                <button
                  type="button"
                  class="h-8 rounded-md px-3 text-xs font-medium"
                  :class="repairCandidateCounts.local > 0 ? 'bg-[var(--tg-accent)] text-white' : 'bg-[var(--tg-section)] text-[var(--tg-muted)]'"
                  :disabled="actionLoading || repairCandidateCounts.local === 0"
                  @click="repairTelegramState"
                >
                  Repair local state
                </button>
              </div>
              <div class="grid grid-cols-2 gap-2 text-xs">
                <Metric label="Expired buttons" :value="repairCandidateCounts.expired" />
                <Metric label="Missing lanes" :value="repairCandidateCounts.orphaned" />
                <Metric label="Lane drift" :value="repairCandidateCounts.drifted" />
                <Metric label="Webhook drift" :value="repairCandidateCounts.webhook" />
              </div>
            </section>

            <section v-if="operationReceipts.length || operationDeliveries.length" class="space-y-3">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Operations</h3>

              <div v-if="operationDeliveries.length" class="space-y-2">
                <div v-for="delivery in operationDeliveries" :key="delivery.id" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                  <div class="flex items-start justify-between gap-3">
                    <div class="min-w-0">
                      <div class="truncate text-sm font-medium">{{ delivery.method || delivery.renderer_version || 'Telegram delivery' }}</div>
                      <div class="mt-1 truncate text-xs text-[var(--tg-muted)]">{{ delivery.status }} · {{ delivery.chat_id }}{{ delivery.topic_id ? ` / ${delivery.topic_id}` : '' }}</div>
                    </div>
                    <button
                      v-if="['failed', 'pending'].includes(delivery.status)"
                      type="button"
                      class="h-8 shrink-0 rounded-md bg-[var(--tg-accent)] px-3 text-xs font-medium text-white"
                      :disabled="actionLoading"
                      @click="retryTelegramDelivery(delivery.id)"
                    >
                      Retry
                    </button>
                  </div>
                  <p v-if="delivery.provider_error_message" class="mt-2 line-clamp-2 text-xs text-red-600 dark:text-red-300">{{ delivery.provider_error_message }}</p>
                </div>
              </div>

              <div v-if="operationReceipts.length" class="space-y-2">
                <div v-for="receipt in operationReceipts" :key="receipt.id" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                  <div class="flex items-start justify-between gap-3">
                    <div class="min-w-0">
                      <div class="truncate text-sm font-medium">{{ receipt.update_type || 'Telegram update' }} #{{ receipt.update_id }}</div>
                      <div class="mt-1 truncate text-xs text-[var(--tg-muted)]">{{ receipt.status }} · retries {{ receipt.retry_count ?? 0 }}</div>
                    </div>
                    <button
                      v-if="['failed', 'received', 'processing'].includes(receipt.status)"
                      type="button"
                      class="h-8 shrink-0 rounded-md bg-[var(--tg-accent)] px-3 text-xs font-medium text-white"
                      :disabled="actionLoading"
                      @click="replayTelegramReceipt(receipt.id)"
                    >
                      Replay
                    </button>
                  </div>
                  <p v-if="receipt.error_message" class="mt-2 line-clamp-2 text-xs text-red-600 dark:text-red-300">{{ receipt.error_message }}</p>
                </div>
              </div>
            </section>

            <section v-if="panelData.recent_lanes?.length" class="space-y-3">
              <div class="flex items-center justify-between">
                <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Lane</h3>
                <select v-model="selectedConversationId" class="h-8 rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] px-2 text-xs">
                  <option v-for="lane in panelData.recent_lanes" :key="lane.id" :value="lane.id">
                    {{ lane.title || lane.channel || lane.chat_id }}
                  </option>
                </select>
              </div>

              <div class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="text-sm font-medium">{{ selectedLane?.title || selectedLane?.channel || selectedLane?.chat_id }}</div>
                <div class="mt-1 text-xs text-[var(--tg-muted)]">
                  {{ selectedLane?.chat_type }} · {{ selectedLane?.topic_id ? `topic ${selectedLane.topic_id}` : 'main lane' }}
                </div>
                <div class="mt-3 grid grid-cols-2 gap-2">
                  <button
                    v-for="mode in laneModes"
                    :key="mode.value"
                    type="button"
                    class="h-8 rounded-md text-xs font-medium"
                    :class="selectedMode === mode.value ? 'bg-[var(--tg-accent)] text-white' : 'bg-[var(--tg-bg)] text-[var(--tg-muted)]'"
                    @click="saveMode(mode.value)"
                  >
                    {{ mode.label }}
                  </button>
                </div>
              </div>

              <div class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <label class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Agent</label>
                <div class="mt-2 flex gap-2">
                  <select v-model="selectedAgentId" class="h-9 min-w-0 flex-1 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm">
                    <option value="">Workspace default</option>
                    <option v-for="agent in panelData.available_agents || []" :key="agent.id" :value="agent.id">
                      {{ agent.name }}
                    </option>
                  </select>
                  <button type="button" class="h-9 rounded-md bg-[var(--tg-accent)] px-3 text-xs font-medium text-white" :disabled="actionLoading" @click="saveAgent">
                    Save
                  </button>
                </div>
              </div>
            </section>

            <section class="space-y-3">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Alerts</h3>
              <div class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="grid grid-cols-2 gap-2">
                  <input v-model="notificationEvent" class="h-9 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm" />
                  <select v-model="notificationSeverity" class="h-9 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm">
                    <option value="normal">normal</option>
                    <option value="high">high</option>
                  </select>
                  <select v-model="notificationMode" class="h-9 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm">
                    <option value="immediate">immediate</option>
                    <option value="silent">silent</option>
                    <option value="digest">digest</option>
                    <option value="batched">batched</option>
                    <option value="off">off</option>
                  </select>
                  <button type="button" class="h-9 rounded-md bg-[var(--tg-accent)] px-3 text-xs font-medium text-white" :disabled="actionLoading || !selectedConversationId" @click="saveNotification">
                    Apply
                  </button>
                </div>
              </div>

              <div class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="grid grid-cols-3 gap-2">
                  <select v-model="digestSchedule" class="h-9 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm">
                    <option value="daily">daily</option>
                    <option value="weekly">weekly</option>
                    <option value="off">off</option>
                  </select>
                  <input v-model="digestTime" class="h-9 rounded-md border border-[var(--tg-border)] bg-[var(--tg-bg)] px-2 text-sm" placeholder="09:00" />
                  <button type="button" class="h-9 rounded-md bg-[var(--tg-accent)] px-3 text-xs font-medium text-white" :disabled="actionLoading || !selectedConversationId" @click="saveDigest">
                    Set
                  </button>
                </div>
              </div>
            </section>
          </div>

          <div v-else-if="!loading && panelData?.type === 'task_detail'" class="space-y-4">
            <section class="space-y-2">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="break-words text-sm font-semibold">{{ panelData.title }}</h2>
                  <p class="mt-1 text-xs text-[var(--tg-muted)]">{{ panelData.agent || 'Unassigned' }} · {{ panelData.status }}</p>
                </div>
                <span class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px]">{{ panelData.priority }}</span>
              </div>
              <p v-if="panelData.description" class="text-sm text-[var(--tg-muted)]">{{ panelData.description }}</p>
            </section>

            <section class="grid grid-cols-2 gap-2 text-xs">
              <Metric label="Steps" :value="panelData.step_counts?.total ?? 0" />
              <Metric label="Elapsed" :value="formatDuration(panelData.elapsed_seconds)" />
              <Metric label="Pending" :value="panelData.step_counts?.pending ?? 0" />
              <Metric label="Done" :value="panelData.step_counts?.completed ?? 0" />
            </section>

            <section v-if="panelData.current_step" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <div class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Current step</div>
              <div class="mt-2 text-sm font-medium">{{ panelData.current_step.description }}</div>
              <div class="mt-1 text-xs text-[var(--tg-muted)]">{{ panelData.current_step.status }} · {{ panelData.current_step.type }}</div>
            </section>

            <section v-if="panelData.actions?.length" class="grid grid-cols-2 gap-2">
              <button
                v-for="action in panelData.actions"
                :key="action"
                type="button"
                class="h-9 rounded-md text-xs font-medium"
                :class="action === 'cancel' ? 'border border-red-300 bg-red-50 text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300' : 'bg-[var(--tg-accent)] text-white'"
                :disabled="actionLoading"
                @click="runTaskAction(action)"
              >
                {{ taskActionLabel(action) }}
              </button>
            </section>

            <section v-if="panelData.steps?.length" class="space-y-2">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Execution</h3>
              <div v-for="step in panelData.steps" :key="step.id" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="text-sm font-medium">{{ step.description }}</div>
                <div class="mt-1 text-xs text-[var(--tg-muted)]">{{ step.status }} · {{ step.type }}</div>
              </div>
            </section>
          </div>

          <div v-else-if="!loading && panelData?.type === 'approval_detail'" class="space-y-4">
            <section class="space-y-2">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="break-words text-sm font-semibold">{{ panelData.title }}</h2>
                  <p class="mt-1 text-xs text-[var(--tg-muted)]">{{ panelData.requester || 'unknown' }} · {{ panelData.status }}</p>
                </div>
                <span class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px]">{{ panelData.type }}</span>
              </div>
              <p v-if="panelData.description" class="text-sm text-[var(--tg-muted)]">{{ panelData.description }}</p>
            </section>

            <section class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <div class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Inspection</div>
              <dl class="mt-2 space-y-2 text-sm">
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Tool</dt>
                  <dd class="min-w-0 break-words text-right">{{ panelData.tool }}</dd>
                </div>
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Amount</dt>
                  <dd class="min-w-0 break-words text-right">{{ panelData.amount || 'n/a' }}</dd>
                </div>
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Audit</dt>
                  <dd class="min-w-0 break-words text-right">{{ panelData.audit_id }}</dd>
                </div>
              </dl>
            </section>

            <section v-if="Object.keys(panelData.arguments || {}).length" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <div class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Arguments</div>
              <dl class="mt-2 space-y-2 text-xs">
                <div v-for="(value, key) in panelData.arguments" :key="key" class="grid grid-cols-[minmax(0,0.45fr)_minmax(0,0.55fr)] gap-2">
                  <dt class="break-words text-[var(--tg-muted)]">{{ key }}</dt>
                  <dd class="break-words text-right">{{ value }}</dd>
                </div>
              </dl>
            </section>

            <section v-if="panelData.responded_by" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3 text-sm">
              {{ panelData.status }} by {{ panelData.responded_by }}
            </section>

            <section v-if="panelData.actions?.length" class="grid grid-cols-2 gap-2">
              <button
                v-for="action in panelData.actions"
                :key="action"
                type="button"
                class="h-9 rounded-md text-xs font-medium"
                :class="action === 'reject' ? 'border border-red-300 bg-red-50 text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300' : 'bg-[var(--tg-accent)] text-white'"
                :disabled="actionLoading"
                @click="runApprovalAction(action)"
              >
                {{ approvalActionLabel(action) }}
              </button>
            </section>
          </div>

          <div v-else-if="!loading && panelData?.type === 'document_detail'" class="space-y-4">
            <section class="space-y-2">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="break-words text-sm font-semibold">{{ panelData.title }}</h2>
                  <p class="mt-1 text-xs text-[var(--tg-muted)]">{{ panelData.author || 'OpenCompany' }} · {{ panelData.is_folder ? 'folder' : panelData.content_format }}</p>
                </div>
                <span v-if="panelData.is_system" class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px]">system</span>
              </div>
            </section>

            <section class="grid grid-cols-3 gap-2 text-xs">
              <Metric label="Children" :value="panelData.children_count ?? 0" />
              <Metric label="Files" :value="panelData.attachments_count ?? 0" />
              <Metric label="Comments" :value="panelData.comments_count ?? 0" />
            </section>

            <section v-if="panelData.parent || panelData.updated_at" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <dl class="space-y-2 text-sm">
                <div v-if="panelData.parent" class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Parent</dt>
                  <dd class="min-w-0 break-words text-right">{{ panelData.parent }}</dd>
                </div>
                <div v-if="panelData.updated_at" class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Updated</dt>
                  <dd class="min-w-0 break-words text-right">{{ formatDate(panelData.updated_at) }}</dd>
                </div>
              </dl>
            </section>

            <section v-if="panelData.content_excerpt" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <div class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Preview</div>
              <p class="mt-2 whitespace-pre-wrap break-words text-sm">{{ panelData.content_excerpt }}</p>
            </section>

            <section v-if="panelData.actions?.length" class="grid grid-cols-1 gap-2">
              <button
                type="button"
                class="h-9 rounded-md bg-[var(--tg-accent)] text-xs font-medium text-white"
                @click="openWebUrl(panelData.web_url)"
              >
                Open in web
              </button>
            </section>
          </div>

          <div v-else-if="!loading && panelData?.type === 'routine_detail'" class="space-y-4">
            <section class="space-y-2">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="break-words text-sm font-semibold">{{ panelData.name }}</h2>
                  <p class="mt-1 text-xs text-[var(--tg-muted)]">{{ panelData.agent || 'Unassigned' }} · {{ panelData.is_active ? 'active' : 'paused' }}</p>
                </div>
                <span class="shrink-0 rounded-md border border-[var(--tg-border)] px-2 py-1 text-[11px]">{{ panelData.kind }}</span>
              </div>
              <p v-if="panelData.description" class="text-sm text-[var(--tg-muted)]">{{ panelData.description }}</p>
            </section>

            <section class="grid grid-cols-2 gap-2 text-xs">
              <Metric label="Runs" :value="panelData.run_count ?? 0" />
              <Metric label="Failures" :value="panelData.consecutive_failures ?? 0" />
              <Metric label="Notify" :value="panelData.notify || 'always'" />
              <Metric label="Timezone" :value="panelData.timezone || 'UTC'" />
            </section>

            <section class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
              <div class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">Schedule</div>
              <dl class="mt-2 space-y-2 text-sm">
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Cron</dt>
                  <dd class="min-w-0 break-words text-right">{{ panelData.cron_expression }}</dd>
                </div>
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Next</dt>
                  <dd class="min-w-0 break-words text-right">{{ formatDate(panelData.next_run_at) }}</dd>
                </div>
                <div class="flex justify-between gap-3">
                  <dt class="text-[var(--tg-muted)]">Last</dt>
                  <dd class="min-w-0 break-words text-right">{{ formatDate(panelData.last_run_at) }}</dd>
                </div>
              </dl>
            </section>

            <section v-if="panelData.last_error" class="rounded-md border border-red-300 bg-red-50 p-3 text-sm text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300">
              {{ panelData.last_error }}
            </section>

            <section v-if="panelData.actions?.length" class="grid grid-cols-2 gap-2">
              <button
                v-for="action in panelData.actions"
                :key="action"
                type="button"
                class="h-9 rounded-md text-xs font-medium"
                :class="action === 'pause' ? 'border border-red-300 bg-red-50 text-red-700 dark:border-red-900 dark:bg-red-950/30 dark:text-red-300' : 'bg-[var(--tg-accent)] text-white'"
                :disabled="actionLoading"
                @click="runRoutineAction(action)"
              >
                {{ routineActionLabel(action) }}
              </button>
            </section>

            <section v-if="panelData.recent_runs?.length" class="space-y-2">
              <h3 class="text-xs font-semibold uppercase tracking-wide text-[var(--tg-muted)]">History</h3>
              <div v-for="run in panelData.recent_runs" :key="run.id" class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3">
                <div class="text-sm font-medium">{{ run.title }}</div>
                <div class="mt-1 text-xs text-[var(--tg-muted)]">{{ run.status }} · {{ formatDate(run.created_at) }}</div>
              </div>
            </section>
          </div>

          <div v-else-if="!loading && panelData" class="space-y-3">
            <template v-if="panelData.type === 'approval_list'">
              <h2 class="text-sm font-semibold">Pending approvals ({{ panelData.pending_count }})</h2>
              <p v-if="panelData.pending_count > panelData.items.length" class="text-sm text-[var(--tg-muted)]">
                Showing the {{ panelData.items.length }} most recent approvals.
              </p>
              <a v-if="panelData.web_url" :href="panelData.web_url" class="inline-block text-sm font-medium underline">
                Open approval queue
              </a>
            </template>
            <h2 v-else class="text-sm font-semibold capitalize">{{ panelTitle }}</h2>
            <div v-if="panelItems.length" class="space-y-2">
              <component
                :is="activePanel === 'notifications' ? 'div' : 'button'"
                v-for="item in panelItems"
                :key="item.id"
                :type="activePanel === 'notifications' ? undefined : 'button'"
                class="w-full rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3 text-left"
                @click="activePanel !== 'notifications' && loadTarget(item.id)"
              >
                <div class="truncate text-sm font-medium">{{ item.label }}</div>
                <div class="mt-1 truncate text-xs text-[var(--tg-muted)]">{{ item.detail }}</div>
              </component>
            </div>
            <p v-else-if="'items' in panelData" class="text-sm text-[var(--tg-muted)]">No items to show.</p>
            <div v-else class="rounded-md border border-[var(--tg-border)] bg-[var(--tg-section)] p-3 text-sm">
              <pre class="whitespace-pre-wrap break-words text-xs">{{ JSON.stringify(panelData, null, 2) }}</pre>
            </div>
          </div>
        </div>
      </section>
    </div>
  </main>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import Metric from './Metric.vue'
import { useTelegramMiniApp, type Command, type PanelName } from './queries'

import { readTelegramLaunch } from './launch'

const params = new URLSearchParams(location.search)
const launch = readTelegramLaunch()
const panels: PanelName[] = ['identity', 'settings', 'approvals', 'tasks', 'files', 'docs', 'routine', 'notifications']
const initialPanel = panels.find(panel => panel === params.get('panel')) ?? 'settings'
const workspaceId = ref(params.get('workspace_id') ?? '')
const workspaceInput = ref(workspaceId.value)
const telegramInitData = ref('')
const activePanel = ref<PanelName>(initialPanel)
const targetId = ref<string | undefined>(params.get('target_id') || undefined)
const {
  session, panelData, workspaceOptions, loading, workspaceLoading, actionLoading, error,
  loadContext, loadDiscovery, loadPanel, execute,
} = useTelegramMiniApp(telegramInitData, workspaceId)
const selectedConversationId = ref('')
const selectedAgentId = ref('')
type LaneMode = Extract<Command, { command: 'set_conversation_mode' }>['mode']
const selectedMode = ref<LaneMode>('command_center')
const notificationEvent = ref('task_failed')
const notificationSeverity = ref('high')
const notificationMode = ref<Extract<Command, { command: 'set_notification' }>['notification_mode']>('immediate')
const digestSchedule = ref<Extract<Command, { command: 'set_digest' }>['schedule']>('daily')
const digestTime = ref('09:00')

const laneModes = [
  { value: 'command_center', label: 'Mention' },
  { value: 'observed', label: 'Observe' },
  { value: 'free_response', label: 'Free' },
  { value: 'ignored', label: 'Ignore' },
] as const

const visiblePanels = computed(() => session.value?.panels ?? [])
const missingWorkspace = computed(() => !workspaceId.value)
const workspaceLabel = computed(() => session.value?.workspace.name || workspaceId.value || 'Mini App')
const panelTitle = computed(() => (panelData.value?.type ?? activePanel.value).replace(/_/g, ' '))
const panelItems = computed(() => {
  const panel = panelData.value
  if (!panel || !('items' in panel)) return []

  return panel.items.map(item => ({
    id: item.id,
    label: ('title' in item && item.title) || ('name' in item && item.name)
      || ('event_type' in item && item.event_type) || item.id,
    detail: ('status' in item && item.status) || ('type' in item && item.type)
      || ('agent' in item && item.agent) || ('severity' in item && item.severity) || ('source' in item && item.source) || '',
  }))
})
const settings = computed(() => panelData.value?.type === 'settings' ? panelData.value : null)
const selectedLane = computed(() => settings.value?.recent_lanes.find(lane => lane.id === selectedConversationId.value))
const linkedTelegramIdentities = computed(() => settings.value?.linked_identities ?? [])
const operationReceipts = computed(() => settings.value?.operations_logs.receipts ?? [])
const operationDeliveries = computed(() => settings.value?.operations_logs.deliveries ?? [])
const repairCandidateCounts = computed(() => {
  const counts = settings.value?.repair_counts ?? { expired: 0, orphaned: 0, drifted: 0, webhook: 0 }
  return { ...counts, local: counts.expired + counts.orphaned + counts.drifted }
})

watch(settings, value => {
  if (value && !selectedLane.value) selectedConversationId.value = value.recent_lanes[0]?.id ?? ''
})
watch(selectedLane, lane => {
  if (!lane) return
  selectedAgentId.value = lane.default_agent?.id ?? ''
  selectedMode.value = laneModes.find(mode => mode.value === lane.mode)?.value ?? 'command_center'
})

onMounted(async () => {
  bootTelegramTheme()
  telegramInitData.value = launch.initData ?? ''
  if (!telegramInitData.value) return
  workspaceId.value ||= workspaceFromStartParam()
  workspaceInput.value = workspaceId.value
  launch.ready?.()
  launch.expand?.()

  if (workspaceId.value) {
    await openWorkspace()
  } else {
    await loadDiscovery()
    const only = workspaceOptions.value[0]
    if (only && workspaceOptions.value.length === 1) await chooseWorkspace(only.id)
  }
})

function bootTelegramTheme() {
  const dark = launch.colorScheme === 'dark'
  const theme = launch.themeParams ?? {}
  const root = document.documentElement
  root.classList.toggle('dark', dark)
  root.classList.toggle('light', !dark)
  root.style.setProperty('--tg-bg', theme.bg_color || (dark ? '#171717' : '#f7f7f7'))
  root.style.setProperty('--tg-section', theme.secondary_bg_color || (dark ? '#262626' : '#ffffff'))
  root.style.setProperty('--tg-text', theme.text_color || (dark ? '#fafafa' : '#111827'))
  root.style.setProperty('--tg-muted', theme.hint_color || '#6b7280')
  root.style.setProperty('--tg-accent', theme.button_color || '#2481cc')
  root.style.setProperty('--tg-border', 'color-mix(in srgb, var(--tg-muted) 24%, transparent)')
}

function workspaceFromStartParam(): string {
  const value = launch.initDataUnsafe?.start_param ?? ''
  const match = value.match(/(?:workspace|w)[_:]([0-9a-fA-F-]{32,36})/)
  return match?.[1] || ''
}

function useWorkspaceInput() {
  const id = workspaceInput.value.trim()
  if (id) void chooseWorkspace(id)
}

async function chooseWorkspace(id: string) {
  workspaceId.value = id
  workspaceInput.value = id
  await openWorkspace()
  syncSelection()
}

async function openWorkspace() {
  const context = await loadContext()
  if (!context) return
  if (!context.panels.includes(activePanel.value)) {
    // An explicit panel link must report the authorization failure.
    if (new URLSearchParams(location.search).has('panel')) {
      await loadPanel(activePanel.value, targetId.value)
      return
    }
    activePanel.value = context.panels[0] ?? 'identity'
    targetId.value = undefined
  }
  await loadPanel(activePanel.value, targetId.value)
}

function selectPanel(panel: PanelName) {
  activePanel.value = panel
  targetId.value = undefined
  syncSelection()
  void loadPanel(panel)
}

function loadTarget(id: string) {
  targetId.value = id
  syncSelection()
  void loadPanel(activePanel.value, id)
}

/** Preserve Telegram's signed launch fragment while recording the selection. */
function syncSelection() {
  const url = new URL(location.href)
  url.searchParams.set('workspace_id', workspaceId.value)
  url.searchParams.set('panel', activePanel.value)
  if (targetId.value) url.searchParams.set('target_id', targetId.value)
  else url.searchParams.delete('target_id')
  history.replaceState(history.state, '', url)
}

function openWebUrl(url: string) {
  // Panel links address first-party records. Never navigate the WebView to an arbitrary URL.
  if (/^\/(?![\/\\])/.test(url)) window.location.assign(url)
}

async function runAction(command: Command) {
  if (await execute(command)) await loadPanel(activePanel.value, targetId.value)
}

function saveAgent() {
  return runAction({
    command: 'set_default_agent',
    target_id: selectedConversationId.value || undefined,
    agent_id: selectedAgentId.value || null,
  })
}

function saveMode(mode: LaneMode) {
  return runAction({ command: 'set_conversation_mode', target_id: selectedConversationId.value, mode })
}

function saveNotification() {
  return runAction({
    command: 'set_notification', target_id: selectedConversationId.value,
    event_type: notificationEvent.value, severity: notificationSeverity.value, notification_mode: notificationMode.value,
  })
}

function saveDigest() {
  return runAction({ command: 'set_digest', target_id: selectedConversationId.value, schedule: digestSchedule.value, time: digestTime.value || undefined })
}

function repairTelegramState() {
  return runAction({ command: 'repair_telegram_state', repair_actions: ['expire_interactions', 'repair_conversations'] })
}

function revokeTelegramIdentity(id: string) {
  return runAction({ command: 'revoke_telegram_identity', target_id: id })
}

function retryTelegramDelivery(id: string) {
  return runAction({ command: 'retry_telegram_delivery', target_id: id })
}

function replayTelegramReceipt(id: string) {
  return runAction({ command: 'replay_telegram_receipt', target_id: id })
}

function runTaskAction(action: 'pause' | 'resume' | 'cancel' | 'open') {
  const panel = panelData.value
  if (panel?.type !== 'task_detail') return
  if (action === 'open') return openWebUrl(panel.web_url)
  return runAction({ command: `${action}_task`, target_id: panel.id })
}

function runApprovalAction(action: 'approve' | 'reject' | 'open') {
  const panel = panelData.value
  if (panel?.type !== 'approval_detail') return
  if (action === 'open') return openWebUrl(panel.web_url)
  return runAction({ command: `${action}_approval`, target_id: panel.id })
}

function runRoutineAction(action: 'run' | 'pause' | 'resume' | 'open') {
  const panel = panelData.value
  if (panel?.type !== 'routine_detail') return
  if (action === 'open') return openWebUrl(panel.web_url)
  return runAction({ command: `${action}_routine`, target_id: panel.id })
}

function panelLabel(panel: string) {
  return panel === 'identity' ? 'Me' : panel
}

function taskActionLabel(action: string) {
  return action === 'open' ? 'Open in web' : action.charAt(0).toUpperCase() + action.slice(1)
}

function approvalActionLabel(action: string) {
  return action === 'open' ? 'Open in web' : action.charAt(0).toUpperCase() + action.slice(1)
}

function routineActionLabel(action: string) {
  return action === 'open' ? 'Open in web' : action.charAt(0).toUpperCase() + action.slice(1)
}

function formatDate(value: string | null | undefined) {
  if (!value) return 'n/a'
  return new Date(value).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
}

function formatDuration(seconds: number | null | undefined) {
  if (!seconds) return '0m'
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${minutes}m`
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`
}
</script>
