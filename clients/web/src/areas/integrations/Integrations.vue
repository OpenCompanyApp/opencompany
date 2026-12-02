<template>
  <div v-if="!isAdmin" class="max-w-6xl mx-auto w-full p-4 md:p-6">
    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">Integrations</h1>
    <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">Workspace admins manage integration settings.</p>
  </div>
  <div v-else class="h-full overflow-hidden flex flex-col">
    <div class="max-w-6xl mx-auto w-full p-4 md:p-6 flex flex-col flex-1 min-h-0">
      <!-- Header -->
      <header class="mb-4 md:mb-6 shrink-0">
        <div class="flex items-center justify-between">
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">Integrations</h1>
          <div class="flex items-center gap-1">
            <RouterLink
              :to="{ name: 'developer-tools' }"
              class="flex items-center gap-1.5 px-2.5 py-1.5 text-xs font-medium text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 rounded-md transition-colors"
            >
              <Icon name="ph:code" class="w-3.5 h-3.5" />
              Tool Catalog
            </RouterLink>
            <RouterLink
              :to="{ name: 'developer-code-console' }"
              class="flex items-center gap-1.5 px-2.5 py-1.5 text-xs font-medium text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 rounded-md transition-colors"
            >
              <Icon name="ph:terminal" class="w-3.5 h-3.5" />
              Code Console
            </RouterLink>
          </div>
        </div>
        <p class="text-sm text-neutral-500 dark:text-neutral-400 mt-1">
          Connect external services and manage API access
        </p>
      </header>

      <!-- Sidebar + Content -->
      <div class="flex flex-col md:flex-row gap-4 md:gap-6 flex-1 min-h-0">
        <!-- Mobile Nav -->
        <div class="flex flex-col gap-3 md:hidden shrink-0">
          <!-- Mobile Search -->
          <div class="relative">
            <Icon name="ph:magnifying-glass" class="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-neutral-400" />
            <input
              v-model="searchQuery"
              data-test="integration-search"
              type="text"
              placeholder="Search integrations..."
              class="w-full pl-8 pr-3 py-2 text-sm rounded-md border border-neutral-200 dark:border-neutral-700 bg-white dark:bg-neutral-800 text-neutral-900 dark:text-white placeholder-neutral-400 focus:outline-none focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500"
            />
            <button
              v-if="searchQuery"
              type="button"
              class="absolute right-2 top-1/2 -translate-y-1/2 text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300"
              @click="searchQuery = ''"
            >
              <Icon name="ph:x" class="w-3.5 h-3.5" />
            </button>
          </div>
          <!-- Mobile Category Pills -->
          <div class="flex gap-1.5 overflow-x-auto pb-1 -mx-4 px-4" style="-ms-overflow-style: none; scrollbar-width: none; -webkit-overflow-scrolling: touch;">
            <button
              type="button"
              :class="[
                'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
                activeCategory === 'all' && !searchQuery
                  ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                  : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400',
              ]"
              @click="setCategory('all')"
            >
              All
            </button>
            <button
              type="button"
              :class="[
                'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
                activeCategory === 'installed' && !searchQuery
                  ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                  : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400',
              ]"
              @click="setCategory('installed')"
            >
              <Icon name="ph:check-circle" class="w-3.5 h-3.5" />
              Installed
              <span
                v-if="installedCount > 0"
                class="text-[10px] px-1 rounded-full bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400"
              >
                {{ installedCount }}
              </span>
            </button>
            <button
              v-for="category in visibleNativeCategories"
              :key="'mobile-' + category.id"
              type="button"
              :class="[
                'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
                activeCategory === category.id && !searchQuery
                  ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                  : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400',
              ]"
              @click="setCategory(category.id)"
            >
              <Icon :name="category.icon" class="w-3.5 h-3.5" />
              {{ category.name }}
            </button>
            <button
              type="button"
              :class="[
                'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
                activeCategory === 'mcp-servers' && !searchQuery
                  ? 'bg-purple-600 text-white'
                  : 'bg-purple-50 dark:bg-purple-900/20 text-purple-700 dark:text-purple-400',
              ]"
              @click="setCategory('mcp-servers')"
            >
              <Icon name="ph:plugs-connected" class="w-3.5 h-3.5" />
              MCP
            </button>
            <button
              type="button"
              :aria-pressed="activeCategory === 'memory' && !searchQuery"
              :class="[
                'flex items-center gap-2 px-3 py-1.5 text-xs font-medium transition-colors rounded-full whitespace-nowrap shrink-0',
                activeCategory === 'memory' && !searchQuery
                  ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                  : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
              ]"
              @click="setCategory('memory')"
            >
              <Icon name="ph:brain" class="w-4 h-4 shrink-0" />
              Memory
            </button>

            <button
              type="button"
              class="ai-gateway-btn flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0"
              @click="showAiGatewayConfigModal = true"
            >
              <Icon name="ph:diamond" class="w-3.5 h-3.5" />
              API
            </button>
          </div>
        </div>

        <!-- Desktop Sidebar -->
        <nav class="hidden md:flex w-52 shrink-0 flex-col gap-1 overflow-y-auto">
          <!-- Search -->
          <div class="relative mb-3">
            <Icon name="ph:magnifying-glass" class="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-neutral-400" />
            <input
              v-model="searchQuery"
              data-test="integration-search"
              type="text"
              placeholder="Search..."
              class="w-full pl-8 pr-3 py-1.5 text-xs rounded-md border border-neutral-200 dark:border-neutral-700 bg-white dark:bg-neutral-800 text-neutral-900 dark:text-white placeholder-neutral-400 focus:outline-none focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500"
            />
            <button
              v-if="searchQuery"
              type="button"
              class="absolute right-2 top-1/2 -translate-y-1/2 text-neutral-400 hover:text-neutral-600 dark:hover:text-neutral-300"
              @click="searchQuery = ''"
            >
              <Icon name="ph:x" class="w-3 h-3" />
            </button>
          </div>

          <!-- All -->
          <button
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeCategory === 'all' && !searchQuery
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            @click="setCategory('all')"
          >
            <Icon name="ph:squares-four" class="w-4 h-4" />
            All
            <span class="ml-auto text-[10px] opacity-60">{{ totalIntegrationCount }}</span>
          </button>

          <!-- Installed -->
          <button
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeCategory === 'installed' && !searchQuery
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            @click="setCategory('installed')"
          >
            <Icon name="ph:check-circle" class="w-4 h-4" />
            Installed
            <span
              v-if="installedCount > 0"
              class="ml-auto text-[10px] px-1.5 py-0.5 rounded-full bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400"
            >
              {{ installedCount }}
            </span>
          </button>

          <!-- Divider -->
          <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />

          <!-- Categories -->
          <button
            v-for="category in visibleNativeCategories"
            :key="category.id"
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeCategory === category.id && !searchQuery
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            @click="setCategory(category.id)"
          >
            <Icon :name="category.icon" class="w-4 h-4" />
            {{ category.name }}
            <span class="ml-auto text-[10px] opacity-60">{{ category.integrations.length }}</span>
          </button>

          <!-- MCP Servers Section -->
          <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />
          <button
            type="button"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
              activeCategory === 'mcp-servers' && !searchQuery
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            @click="setCategory('mcp-servers')"
          >
            <Icon name="ph:plugs-connected" class="w-4 h-4" />
            MCP Servers
            <span v-if="mcpCategory" class="ml-auto text-[10px] opacity-60">{{ mcpCategory.integrations.length }}</span>
          </button>

          <button
            type="button"
            :aria-pressed="activeCategory === 'memory' && !searchQuery"
            :class="[
              'flex items-center gap-2 px-3 py-1.5 text-xs font-medium transition-colors rounded-md w-full text-left',
              activeCategory === 'memory' && !searchQuery
                ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
            ]"
            @click="setCategory('memory')"
          >
            <Icon name="ph:brain" class="w-4 h-4 shrink-0" />
            Memory
          </button>

          <!-- AI Gateway -->
          <button
            type="button"
            class="ai-gateway-btn flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full"
            @click="showAiGatewayConfigModal = true"
          >
            <Icon name="ph:diamond" class="w-4 h-4" />
            AI Gateway
          </button>

          <!-- Add MCP Server -->
          <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />
          <button
            type="button"
            class="flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium text-purple-600 dark:text-purple-400 hover:bg-purple-50 dark:hover:bg-purple-900/20 transition-colors text-left w-full"
            @click="openAddMcpServer"
          >
            <Icon name="ph:plus-circle" class="w-4 h-4" />
            Add MCP Server
          </button>
        </nav>

        <!-- Main Content -->
        <main class="flex-1 min-w-0 overflow-y-auto">
          <div
            v-if="integrationStatusError && activeCategory !== 'memory'"
            role="alert"
            class="mb-4 flex items-center justify-between gap-3 rounded-lg border border-red-200 bg-red-50 px-4 py-3 text-sm text-red-700 dark:border-red-800/70 dark:bg-red-950/30 dark:text-red-300"
          >
            {{ integrationStatusError }}
            <button type="button" class="shrink-0 underline" @click="loadIntegrationStatus">Retry</button>
          </div>
          <p v-if="loadingDirectory && activeCategory !== 'memory'" role="status" class="mb-4 text-sm text-neutral-500 dark:text-neutral-400">
            Loading integrations…
          </p>

          <!-- Search Results -->
          <template v-if="searchQuery">
            <div class="mb-4">
              <h2 class="text-sm font-medium text-neutral-900 dark:text-white">
                Search results for "{{ searchQuery }}"
              </h2>
              <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">
                {{ searchResults.length }} integration{{ searchResults.length === 1 ? '' : 's' }} found
              </p>
            </div>

            <div v-if="searchResults.length > 0" class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
              <IntegrationCard
                v-for="integration in searchResults"
                :key="integration.id"
                :integration="integration"
                @install="handleInstall"
                @uninstall="handleUninstall"
                @configure="handleConfigure"
              />
            </div>

            <div v-else-if="!loadingDirectory && !integrationStatusError" class="text-center py-16">
              <Icon name="ph:magnifying-glass" class="w-10 h-10 text-neutral-300 dark:text-neutral-600 mx-auto mb-3" />
              <p class="text-sm text-neutral-500 dark:text-neutral-400">No integrations match your search</p>
            </div>
          </template>

          <MemoryPanel v-else-if="activeCategory === 'memory'" />

          <!-- Installed View -->
          <template v-else-if="activeCategory === 'installed'">
            <!-- Connected Services -->
            <section class="mb-8">
              <h2 class="text-sm font-medium text-neutral-900 dark:text-white mb-3">Connected Services</h2>

              <div v-if="connectedServices.length > 0" class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3 mb-6">
                <IntegrationCard
                  v-for="service in installedIntegrations"
                  :key="service.id"
                  :integration="service"
                  @install="handleInstall"
                  @uninstall="handleUninstall"
                  @configure="handleConfigure"
                />
              </div>

              <div v-else-if="!loadingDirectory && !integrationStatusError" class="rounded-lg bg-white dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-800 px-4 py-8 text-center mb-6">
                <Icon name="ph:plugs-connected" class="w-8 h-8 text-neutral-300 dark:text-neutral-600 mx-auto mb-2" />
                <p class="text-sm text-neutral-500 dark:text-neutral-400">No connected services</p>
                <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-1">
                  Browse the
                  <button type="button" class="text-neutral-900 dark:text-white underline" @click="setCategory('all')">
                    library
                  </button>
                  to connect integrations
                </p>
              </div>
            </section>

            <!-- Telegram Agent Shell -->
            <section v-if="telegramIntegrationInstalled" class="mb-8">
              <div class="flex flex-col gap-3 rounded-lg bg-white dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-800 p-4">
                <div class="flex flex-col gap-3 md:flex-row md:items-start md:justify-between">
                  <div>
                    <h2 class="text-sm font-medium text-neutral-900 dark:text-white flex items-center gap-2">
                      <Icon name="ph:telegram-logo" class="w-4 h-4 text-sky-500" />
                      Telegram agent shell
                    </h2>
                    <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-1">
                      Health, command sync, webhook repair, and delivery operations for the agent-first Telegram bot.
                    </p>
                  </div>
                  <div class="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="runTelegramHealthCheck"
                    >
                      <Icon :name="telegramAction === 'health' ? 'ph:circle-notch' : 'ph:pulse'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'health' }" />
                      Health
                    </button>
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="syncTelegramBotProfile"
                    >
                      <Icon :name="telegramAction === 'sync' ? 'ph:circle-notch' : 'ph:arrows-clockwise'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'sync' }" />
                      Sync bot UX
                    </button>
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="sendTelegramTest"
                    >
                      <Icon :name="telegramAction === 'test' ? 'ph:circle-notch' : 'ph:paper-plane-tilt'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'test' }" />
                      Test send
                    </button>
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="setupTelegramWebhook"
                    >
                      <Icon :name="telegramAction === 'webhook' ? 'ph:circle-notch' : 'ph:webhooks-logo'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'webhook' }" />
                      Reset webhook
                    </button>
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="rotateTelegramSecret"
                    >
                      <Icon :name="telegramAction === 'rotate' ? 'ph:circle-notch' : 'ph:key'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'rotate' }" />
                      Rotate secret
                    </button>
                    <button
                      type="button"
                      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                      :disabled="telegramAction !== null"
                      @click="repairTelegramLocalState"
                    >
                      <Icon :name="telegramAction === 'repair' ? 'ph:circle-notch' : 'ph:wrench'" class="w-3.5 h-3.5" :class="{ 'animate-spin': telegramAction === 'repair' }" />
                      Repair local state
                    </button>
                  </div>
                </div>

                <div v-if="telegramError" class="rounded-md border border-red-200 bg-red-50 px-3 py-2 text-xs text-red-700 dark:border-red-800/70 dark:bg-red-950/30 dark:text-red-300">
                  {{ telegramError }}
                </div>
                <div v-if="telegramNotice" class="rounded-md border border-green-200 bg-green-50 px-3 py-2 text-xs text-green-700 dark:border-green-800/70 dark:bg-green-950/30 dark:text-green-300">
                  {{ telegramNotice }}
                </div>

                <div class="grid grid-cols-2 lg:grid-cols-4 gap-2">
                  <div
                    v-for="stat in telegramStats"
                    :key="stat.label"
                    class="rounded-md border border-neutral-200 dark:border-neutral-800 bg-neutral-50 dark:bg-neutral-950/40 px-3 py-2"
                  >
                    <p class="text-[11px] text-neutral-500 dark:text-neutral-400">{{ stat.label }}</p>
                    <p class="mt-1 text-sm font-medium text-neutral-900 dark:text-white">{{ stat.value }}</p>
                  </div>
                </div>

                <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
                  <div class="rounded-md border border-neutral-200 dark:border-neutral-800 divide-y divide-neutral-100 dark:divide-neutral-800">
                    <div class="px-3 py-2 flex items-center justify-between">
                      <p class="text-xs font-medium text-neutral-900 dark:text-white">Delivery queue</p>
                      <button
                        type="button"
                        class="text-[11px] text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white"
                        @click="loadTelegramOperations"
                      >
                        Refresh
                      </button>
                    </div>
                    <div v-if="telegramDeliveryLogs.length" class="divide-y divide-neutral-100 dark:divide-neutral-800">
                      <div v-for="delivery in telegramDeliveryLogs" :key="delivery.id" class="px-3 py-2 flex items-center gap-3">
                        <div class="min-w-0 flex-1">
                          <p class="text-xs font-medium text-neutral-900 dark:text-white truncate">
                            {{ delivery.method || 'sendMessage' }} · {{ delivery.status }}
                          </p>
                          <p class="text-[11px] text-neutral-500 dark:text-neutral-400 truncate">
                            Chat {{ delivery.chat_id }}{{ delivery.telegram_message_id ? ` · message ${delivery.telegram_message_id}` : '' }}
                          </p>
                        </div>
                        <button
                          v-if="delivery.status === 'failed'"
                          type="button"
                          class="shrink-0 inline-flex items-center gap-1 px-2 py-1 text-[11px] rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                          :disabled="telegramAction !== null"
                          @click="retryTelegramDelivery(delivery.id)"
                        >
                          <Icon name="ph:arrow-clockwise" class="w-3 h-3" />
                          Retry
                        </button>
                      </div>
                    </div>
                    <p v-else class="px-3 py-5 text-xs text-neutral-500 dark:text-neutral-400 text-center">
                      No recent Telegram deliveries.
                    </p>
                  </div>

                  <div class="rounded-md border border-neutral-200 dark:border-neutral-800 divide-y divide-neutral-100 dark:divide-neutral-800">
                    <div class="px-3 py-2 flex items-center justify-between">
                      <p class="text-xs font-medium text-neutral-900 dark:text-white">Webhook receipts</p>
                      <span class="text-[11px] text-neutral-500 dark:text-neutral-400">{{ telegramReceiptLogs.length }}</span>
                    </div>
                    <div v-if="telegramReceiptLogs.length" class="divide-y divide-neutral-100 dark:divide-neutral-800">
                      <div v-for="receipt in telegramReceiptLogs" :key="receipt.id" class="px-3 py-2 flex items-center gap-3">
                        <div class="min-w-0 flex-1">
                          <p class="text-xs font-medium text-neutral-900 dark:text-white truncate">
                            {{ receipt.update_type || 'update' }} · {{ receipt.status }}
                          </p>
                          <p class="text-[11px] text-neutral-500 dark:text-neutral-400 truncate">
                            Update {{ receipt.update_id }}{{ receipt.retry_count ? ` · ${receipt.retry_count} retries` : '' }}
                          </p>
                        </div>
                        <button
                          v-if="receipt.status === 'failed'"
                          type="button"
                          class="shrink-0 inline-flex items-center gap-1 px-2 py-1 text-[11px] rounded-md border border-neutral-200 dark:border-neutral-700 text-neutral-600 dark:text-neutral-300 hover:bg-neutral-100 dark:hover:bg-neutral-800 disabled:opacity-60"
                          :disabled="telegramAction !== null"
                          @click="replayTelegramReceipt(receipt.id)"
                        >
                          <Icon name="ph:play" class="w-3 h-3" />
                          Replay
                        </button>
                      </div>
                    </div>
                    <p v-else class="px-3 py-5 text-xs text-neutral-500 dark:text-neutral-400 text-center">
                      No recent Telegram webhook receipts.
                    </p>
                  </div>
                </div>
              </div>
            </section>

            <!-- API Keys Section -->
            <section>
              <div class="flex items-center justify-between mb-3">
                <h2 class="text-sm font-medium text-neutral-900 dark:text-white">API Keys</h2>
                <button
                  type="button"
                  class="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800 transition-colors duration-150"
                  @click="generateApiKey"
                >
                  <Icon name="ph:key" class="w-3.5 h-3.5" />
                  Generate key
                </button>
              </div>

              <div
                v-if="apiKeysError"
                class="rounded-lg border border-red-200 bg-red-50 px-4 py-3 text-sm text-red-700 dark:border-red-800/70 dark:bg-red-950/30 dark:text-red-300"
              >
                {{ apiKeysError }}
              </div>

              <div v-else-if="apiKeys.length > 0" class="rounded-lg bg-white dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-800 divide-y divide-neutral-100 dark:divide-neutral-800">
                <div
                  v-for="key in apiKeys"
                  :key="key.id"
                  class="px-4 py-3"
                >
                  <div class="flex items-start gap-3">
                    <div class="flex-1 min-w-0">
                      <p class="text-sm font-medium text-neutral-900 dark:text-white">{{ key.name }}</p>
                      <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-1 font-mono">
                        {{ key.masked_key }}
                      </p>
                      <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-1">
                        Created {{ formatRelativeDate(key.created_at) }} · Last used {{ key.last_used_at ? formatRelativeDate(key.last_used_at) : 'Never' }}
                      </p>
                    </div>
                    <button
                      type="button"
                      class="p-1.5 text-neutral-400 hover:text-red-500 transition-colors shrink-0"
                      :aria-label="`Revoke ${key.name}`"
                      @click="revokeApiKey(key.id)"
                    >
                      <Icon name="ph:trash" class="w-4 h-4" />
                    </button>
                  </div>
                </div>
              </div>

              <div v-else class="rounded-lg bg-white dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-800 px-4 py-8 text-center">
                <Icon name="ph:key" class="w-8 h-8 text-neutral-300 dark:text-neutral-600 mx-auto mb-2" />
                <p class="text-sm text-neutral-500 dark:text-neutral-400">No API keys</p>
                <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-1">Generate a key to access the API programmatically</p>
              </div>
            </section>
          </template>

          <!-- All Integrations View -->
          <template v-else-if="activeCategory === 'all'">
            <section v-for="category in visibleNativeCategories" :key="category.id" class="mb-8 last:mb-0">
              <h3 class="text-sm font-medium text-neutral-900 dark:text-white mb-3 flex items-center gap-2">
                <Icon :name="category.icon" class="w-4 h-4 text-neutral-500" />
                {{ category.name }}
              </h3>
              <div class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
                <IntegrationCard
                  v-for="integration in category.integrations"
                  :key="integration.id"
                  :integration="integration"
                  @install="handleInstall"
                  @uninstall="handleUninstall"
                  @configure="handleConfigure"
                />
              </div>
            </section>

            <!-- MCP Servers in All view -->
            <section v-if="mcpCategory" class="mb-8">
              <div class="flex items-center justify-between mb-3">
                <h3 class="text-sm font-medium text-neutral-900 dark:text-white flex items-center gap-2">
                  <Icon name="ph:plugs-connected" class="w-4 h-4 text-purple-500" />
                  MCP Servers
                </h3>
                <button
                  type="button"
                  class="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md text-purple-600 dark:text-purple-400 hover:bg-purple-50 dark:hover:bg-purple-900/20 transition-colors"
                  @click="openAddMcpServer"
                >
                  <Icon name="ph:plus" class="w-3.5 h-3.5" />
                  Add Server
                </button>
              </div>
              <div class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
                <IntegrationCard
                  v-for="integration in mcpCategory.integrations"
                  :key="integration.id"
                  :integration="integration"
                  @install="handleInstall"
                  @uninstall="handleUninstall"
                  @configure="handleConfigure"
                />
              </div>
            </section>
          </template>

          <!-- Single Category View -->
          <template v-else>
            <div v-if="selectedCategory" class="mb-4">
              <div class="flex items-center justify-between">
                <h2 class="text-sm font-medium text-neutral-900 dark:text-white flex items-center gap-2">
                  <Icon :name="selectedCategory.icon" class="w-4 h-4 text-neutral-500" />
                  {{ selectedCategory.name }}
                </h2>
                <button
                  v-if="activeCategory === 'mcp-servers'"
                  type="button"
                  class="flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-md bg-purple-600 text-white hover:bg-purple-700 transition-colors"
                  @click="openAddMcpServer"
                >
                  <Icon name="ph:plus" class="w-3.5 h-3.5" />
                  Add MCP Server
                </button>
              </div>
            </div>
            <div v-if="selectedCategory && selectedCategory.integrations.length > 0" class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
              <IntegrationCard
                v-for="integration in selectedCategory.integrations"
                :key="integration.id"
                :integration="integration"
                @install="handleInstall"
                @uninstall="handleUninstall"
                @configure="handleConfigure"
              />
            </div>
            <div v-else-if="activeCategory === 'mcp-servers'" class="rounded-lg bg-white dark:bg-neutral-900 border border-neutral-200 dark:border-neutral-800 px-4 py-12 text-center">
              <Icon name="ph:plugs-connected" class="w-10 h-10 text-neutral-300 dark:text-neutral-600 mx-auto mb-3" />
              <p class="text-sm text-neutral-500 dark:text-neutral-400">No MCP servers connected</p>
              <p class="text-xs text-neutral-400 dark:text-neutral-500 mt-1 mb-4">
                Connect a remote MCP server to expose its tools to your agents
              </p>
              <button
                type="button"
                class="inline-flex items-center gap-1.5 px-4 py-2 text-xs font-medium rounded-md bg-purple-600 text-white hover:bg-purple-700 transition-colors"
                @click="openAddMcpServer"
              >
                <Icon name="ph:plus" class="w-3.5 h-3.5" />
                Add MCP Server
              </button>
            </div>
          </template>
        </main>
      </div>
    </div>

    <!-- AI Provider Config Modal -->
    <ProviderConfigModal
      v-model:open="showProviderConfigModal"
      :integration-id="activeProviderId"
      @saved="loadIntegrationStatus"
    />

    <!-- Codex Config Modal -->
    <CodexConfigModal
      v-model:open="showCodexConfigModal"
      @saved="loadIntegrationStatus"
    />

    <!-- Dynamic Config Modal (static config_fields entries: chat platforms, web providers) -->
    <DynamicConfigModal
      v-model:open="showDynamicConfigModal"
      :integration-id="dynamicIntegrationId"
      :kind="dynamicKind"
      :schema="dynamicConfigSchema"
      :meta="dynamicIntegrationMeta"
      @saved="loadIntegrationStatus"
    />

    <!-- AI Gateway Config Modal -->
    <AiGatewayConfigModal
      v-model:open="showAiGatewayConfigModal"
      @keys-changed="loadApiKeys"
    />

    <!-- MCP Server Config Modal -->
    <McpConfigModal
      v-model:open="showMcpConfigModal"
      :server-id="activeMcpServerId"
      @saved="loadMcpServers"
      @deleted="loadMcpServers"
    />

  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { components } from '@/api/schema'
import Icon from '@/components/shared/Icon.vue'
import Modal from '@/components/shared/Modal.vue'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import IntegrationCard, { type Integration } from './IntegrationCard.vue'
import ProviderConfigModal from './ProviderConfigModal.vue'
import CodexConfigModal from './CodexConfigModal.vue'
import DynamicConfigModal from './DynamicConfigModal.vue'
import McpConfigModal from './McpConfigModal.vue'
import MemoryPanel from './MemoryPanel.vue'
import AiGatewayConfigModal from './AiGatewayConfigModal.vue'
import { providerKind, useIntegrationQueries, type Provider, type ProviderKind } from './queries'
import { useIntegrationMutations } from './mutations'

const route = useRoute()
const router = useRouter()
const toasts = useToast()
const { isAdmin } = useCurrentWorkspace()
const queries = useIntegrationQueries()
const mutations = useIntegrationMutations()

const activeCategory = ref(typeof route.query.category === 'string' ? route.query.category : route.query.q ? 'all' : 'installed')
const searchQuery = ref(typeof route.query.q === 'string' ? route.query.q : '')
const integrationStatusError = ref<string | null>(null)
const apiKeysError = ref<string | null>(null)
const telegramError = ref<string | null>(null)
const telegramNotice = ref<string | null>(null)
const telegramAction = ref<'health' | 'sync' | 'test' | 'webhook' | 'rotate' | 'repair' | 'retry' | 'replay' | null>(null)
const telegramOperations = ref<Awaited<ReturnType<typeof queries.telegram>> | null>(null)
const telegramProfile = ref<components['schemas']['TelegramBotProfile'] | null>(null)
const loadingDirectory = ref(true)

interface IntegrationCategory {
  id: string
  name: string
  icon: string
  integrations: Integration[]
}

const showProviderConfigModal = ref(false)
const activeProviderId = ref('')
const showCodexConfigModal = ref(false)
const showDynamicConfigModal = ref(false)
const dynamicIntegrationId = ref('')
const dynamicKind = ref<ProviderKind>('chat')
const dynamicConfigSchema = ref<Provider['fields']>([])
const dynamicIntegrationMeta = ref({ name: '', description: '', icon: 'ph:gear' })
const showAiGatewayConfigModal = ref(false)
const showMcpConfigModal = ref(false)
const activeMcpServerId = ref<string>()
const installingMcpId = ref<string | null>(null)
const apiKeys = ref<components['schemas']['GatewayKey'][]>([])
const directory = ref<Record<ProviderKind, Provider[]>>({ ai: [], chat: [], web: [] })
const mcpServers = ref<components['schemas']['McpServer'][]>([])

const formatRelativeDate = (date: string | null): string => {
  if (!date) return 'Unknown'
  const value = new Date(date)
  const minutes = Math.floor((Date.now() - value.getTime()) / 60_000)
  if (minutes < 1) return 'just now'
  if (minutes < 60) return `${minutes}m ago`
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h ago`
  if (minutes < 43_200) return `${Math.floor(minutes / 1440)}d ago`
  return value.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' })
}

function errorMessage(error: unknown, fallback: string) {
  return error instanceof Error ? error.message : fallback
}

async function loadApiKeys() {
  apiKeysError.value = null
  try {
    apiKeys.value = await queries.gatewayKeys()
  } catch (error) {
    apiKeysError.value = errorMessage(error, 'Could not load API keys.')
  }
}

async function loadMcpServers() {
  try {
    mcpServers.value = await queries.mcpServers()
  } catch (error) {
    toasts.error('Could not reload MCP servers', errorMessage(error, 'Try again.'))
  }
}

async function loadIntegrationStatus() {
  loadingDirectory.value = true
  integrationStatusError.value = null

  // Each category can render as soon as its request finishes. A failed
  // Telegram or MCP request must not hide usable AI and web providers.
  const results = await Promise.allSettled([
    ...(['ai', 'chat', 'web'] as const).map(async kind => {
      directory.value[kind] = await queries.providers(kind)
      if (kind === 'chat' && telegramIntegrationInstalled.value) void loadTelegramOperations()
    }),
    queries.mcpServers().then(servers => { mcpServers.value = servers }),
  ])
  if (results.some(result => result.status === 'rejected')) {
    integrationStatusError.value = 'Some integrations could not load.'
  }
  loadingDirectory.value = false
}

let searchTimer: ReturnType<typeof setTimeout> | null = null
function replaceIntegrationUrl() {
  const category = activeCategory.value === 'installed' ? undefined : activeCategory.value
  const q = searchQuery.value.trim() || undefined
  if (route.query.category !== category || route.query.q !== q) {
    void router.replace({ query: { category, q } })
  }
}
function setCategory(category: string) {
  activeCategory.value = category
  searchQuery.value = ''
}
watch(searchQuery, () => {
  if (searchTimer) clearTimeout(searchTimer)
  searchTimer = setTimeout(replaceIntegrationUrl, 250)
})
watch(activeCategory, replaceIntegrationUrl)
watch(() => route.query, query => {
  activeCategory.value = typeof query.category === 'string' ? query.category : query.q ? 'all' : 'installed'
  searchQuery.value = typeof query.q === 'string' ? query.q : ''
})
onBeforeUnmount(() => { if (searchTimer) clearTimeout(searchTimer) })

onMounted(() => {
  if (route.query.linked === '1') toasts.success('Telegram linked to your OpenCompany account.')
  if (typeof route.query.link_error === 'string') {
    const errors: Record<string, string> = {
      expired: 'That Telegram link expired. Send /link again in Telegram.',
      invalid: 'That Telegram link is no longer valid. Send /link again in Telegram.',
      conflict: 'That Telegram account is already linked to another user.',
    }
    toasts.error(errors[route.query.link_error] ?? 'Could not link the Telegram account.')
  }
  if (route.query.linked || route.query.link_error) replaceIntegrationUrlAfterLink()
  if (isAdmin.value) {
    void loadIntegrationStatus()
    void loadApiKeys()
  }
})
function replaceIntegrationUrlAfterLink() {
  const { linked: _linked, link_error: _error, ...query } = route.query
  void router.replace({ query })
}

function providerCards(kind: ProviderKind, category: string): Integration[] {
  return directory.value[kind].map(provider => ({
    id: `${kind}:${provider.id}`,
    configId: provider.id,
    name: provider.name,
    icon: provider.icon,
    description: provider.description,
    category,
    type: 'native',
    installed: provider.enabled,
    configured: provider.configured,
    configurable: true,
  }))
}

function serverCards(): Integration[] {
  return mcpServers.value.map(server => ({
    id: `mcp:${server.id}`,
    name: server.name,
    icon: server.icon || 'ph:plugs-connected',
    description: server.description || 'Remote MCP server',
    category: 'mcp-servers',
    type: 'mcp',
    installed: server.enabled,
    configured: true,
    mcpServerId: server.id,
    toolCount: server.tools.length,
    url: server.url ?? undefined,
    badge: 'mcp',
  }))
}

const suggestions: Integration[] = [
      {
        id: 'mcp-suggested-deepwiki',
        name: 'DeepWiki',
        icon: 'ph:book-open',
        description: 'GitHub repo documentation & code understanding',
        installed: false,
        badge: 'mcp' as const,
        type: 'mcp' as const,
        suggestedMcpConfig: {
          url: 'https://mcp.deepwiki.com/mcp',
          auth_type: 'none' as const,
          icon: 'ph:book-open',
          description: 'GitHub repo documentation & code understanding',
        },
      },
      {
        id: 'mcp-suggested-context7',
        name: 'Context7',
        icon: 'ph:books',
        description: 'Library & framework documentation search',
        installed: false,
        badge: 'mcp' as const,
        type: 'mcp' as const,
        suggestedMcpConfig: {
          url: 'https://context7.liam.sh/mcp',
          auth_type: 'none' as const,
          icon: 'ph:books',
          description: 'Library & framework documentation search',
        },
      },
      {
        id: 'mcp-suggested-cloudflare',
        name: 'Cloudflare Docs',
        icon: 'ph:cloud',
        description: 'Cloudflare technical documentation',
        installed: false,
        badge: 'mcp' as const,
        type: 'mcp' as const,
        suggestedMcpConfig: {
          url: 'https://docs.mcp.cloudflare.com/mcp',
          auth_type: 'none' as const,
          icon: 'ph:cloud',
          description: 'Cloudflare technical documentation',
        },
      },
      {
        id: 'mcp-suggested-exa',
        name: 'Exa Search',
        icon: 'ph:magnifying-glass',
        description: 'Web search, company research & code discovery',
        installed: false,
        badge: 'mcp' as const,
        type: 'mcp' as const,
        suggestedMcpConfig: {
          url: 'https://mcp.exa.ai/mcp',
          auth_type: 'none' as const,
          icon: 'ph:magnifying-glass',
          description: 'Web search, company research & code discovery',
        },
      },
    ]

function mcpCards(): Integration[] {
  const servers = serverCards()
  const used = new Set<string>()
  const recommended = suggestions.map(suggestion => {
    const server = servers.find(item => item.url === suggestion.suggestedMcpConfig?.url && !used.has(item.id))
    if (!server) return suggestion
    used.add(server.id)

    return { ...suggestion, ...server }
  })
  return [...recommended, ...servers.filter(server => !used.has(server.id))]
}

const integrationCategories = computed<IntegrationCategory[]>(() => {
  return [
    { id: 'ai-models', name: 'AI Models', icon: 'ph:brain', integrations: providerCards('ai', 'ai-models') },
    { id: 'chat-platforms', name: 'Chat Platforms', icon: 'ph:chat-dots', integrations: providerCards('chat', 'chat-platforms') },
    { id: 'web-providers', name: 'Web Providers', icon: 'ph:globe', integrations: providerCards('web', 'web-providers') },
    {
      id: 'mcp-servers', name: 'MCP Servers', icon: 'ph:plugs-connected',
      integrations: mcpCards(),
    },
  ]
})

const integrationCardKey = (integration: Integration) => integration.id
const visibleNativeCategories = computed(() => integrationCategories.value.filter(category => category.id !== 'mcp-servers' && category.integrations.length > 0))
const mcpCategory = computed(() => integrationCategories.value.find(category => category.id === 'mcp-servers'))
const selectedCategory = computed(() => integrationCategories.value.find(category => category.id === activeCategory.value))
const allCards = computed(() => integrationCategories.value.flatMap(category => category.integrations))
const totalIntegrationCount = computed(() => allCards.value.length)
const installedIntegrations = computed(() => allCards.value.filter(integration => integration.installed))
const connectedServices = installedIntegrations
const installedCount = computed(() => installedIntegrations.value.length)
const telegramIntegrationInstalled = computed(() => installedIntegrations.value.some(integration => integration.configId === 'telegram'))
const telegramDeliveryLogs = computed(() => telegramOperations.value?.deliveries ?? [])
const telegramReceiptLogs = computed(() => telegramOperations.value?.receipts ?? [])
const telegramStats = computed(() => [
  { label: 'Health', value: telegramProfile.value?.health_status || (telegramOperations.value?.stale_health_profile ? 'stale' : 'unknown') },
  { label: 'Failed receipts', value: telegramOperations.value?.failed_receipts_24h ?? 0 },
  { label: 'Failed deliveries', value: telegramOperations.value?.failed_deliveries_24h ?? 0 },
  { label: 'Repair candidates', value: telegramOperations.value?.repair_candidate_count ?? 0 },
])
const searchResults = computed(() => {
  const query = searchQuery.value.trim().toLowerCase()
  if (!query) return []
  return allCards.value.filter(card => card.name.toLowerCase().includes(query) || card.description.toLowerCase().includes(query))
})

async function loadTelegramOperations() {
  if (!telegramIntegrationInstalled.value) return
  try {
    telegramOperations.value = await queries.telegram()
    telegramProfile.value = telegramOperations.value.profile
  } catch (error) {
    telegramError.value = errorMessage(error, 'Could not load Telegram operations.')
  }
}

async function runTelegramAction(action: NonNullable<typeof telegramAction.value>, run: () => Promise<string>) {
  if (telegramAction.value) return
  telegramAction.value = action
  telegramError.value = null
  telegramNotice.value = null
  try {
    telegramNotice.value = await run()
    await loadTelegramOperations()
  } catch (error) {
    telegramError.value = errorMessage(error, 'Telegram action failed.')
    await loadTelegramOperations()
  } finally {
    telegramAction.value = null
  }
}

const runTelegramHealthCheck = () => runTelegramAction('health', async () => {
  const profile = await mutations.telegramProfile('health-check')
  return `Telegram health is ${profile.health_status || 'unknown'}.`
})
const syncTelegramBotProfile = () => runTelegramAction('sync', async () => {
  const profile = await mutations.telegramProfile('profile-sync')
  return `Telegram commands ${profile.command_sync_status || 'synced'}; profile ${profile.profile_sync_status || 'synced'}.`
})
const sendTelegramTest = () => runTelegramAction('test', async () => {
  const { delivery, target } = await mutations.testTelegram()
  if (delivery.status === 'failed') throw new Error('Telegram rejected the test message.')
  return delivery.status === 'sent' ? `Telegram test sent to ${target}.` : `Telegram test queued for ${target}.`
})
const setupTelegramWebhook = () => {
  if (!window.confirm('Reset the live Telegram webhook to this OpenCompany URL?')) return
  return runTelegramAction('webhook', async () => {
    const profile = await mutations.telegramProfile('webhook')
    return profile.webhook_url ? `Telegram webhook reset to ${profile.webhook_url}.` : 'Telegram webhook reset.'
  })
}
const rotateTelegramSecret = () => {
  if (!window.confirm('Rotate the live Telegram webhook secret and re-register the webhook now?')) return
  return runTelegramAction('rotate', async () => {
    await mutations.telegramProfile('webhook/secret-rotation')
    return 'Telegram webhook secret rotated and registered.'
  })
}
const repairTelegramLocalState = () => runTelegramAction('repair', async () => {
  await mutations.repairTelegram({ actions: ['expire_interactions', 'repair_conversations'] })
  return 'Telegram local state repair completed.'
})
const retryTelegramDelivery = (delivery: string) => runTelegramAction('retry', async () => {
  await mutations.retryTelegram(delivery)
  return 'Telegram delivery retry queued.'
})
const replayTelegramReceipt = (receipt: string) => runTelegramAction('replay', async () => {
  await mutations.replayTelegram(receipt)
  return 'Telegram webhook receipt replay queued.'
})

const generateApiKey = () => { showAiGatewayConfigModal.value = true }
async function revokeApiKey(id: string) {
  try {
    await mutations.revokeKey(id)
    await loadApiKeys()
  } catch (error) {
    apiKeysError.value = errorMessage(error, 'Could not revoke the API key.')
  }
}

async function openDynamicModal(integration: Integration | string) {
  const provider = typeof integration === 'string' ? integration : integration.configId
  if (!provider) return
  const kind = providerKind(typeof integration === 'string' ? undefined : integration.category)
  try {
    const data = await queries.provider(kind, provider)
    dynamicIntegrationId.value = provider
    dynamicKind.value = kind
    dynamicConfigSchema.value = data.fields
    dynamicIntegrationMeta.value = { name: data.name, description: data.description, icon: data.icon }
    showDynamicConfigModal.value = true
  } catch (error) {
    toasts.error('Could not load configuration', errorMessage(error, 'Try again.'))
  }
}

async function handleInstall(integration: Integration) {
  const config = integration.suggestedMcpConfig
  if (!config || integration.mcpServerId) return handleConfigure(integration)
  if (installingMcpId.value) return
  installingMcpId.value = integration.id
  try {
    const server = await mutations.createMcp({ ...config, name: integration.name })
    if (!server.enabled) toasts.error('MCP server saved', 'Tool discovery failed. Open its settings to check the connection.')
    await loadMcpServers()
  } catch (error) {
    toasts.error('Could not register MCP server', errorMessage(error, 'Try again.'))
  } finally {
    installingMcpId.value = null
  }
}

function handleConfigure(integration: Integration) {
  if (integration.mcpServerId) {
    activeMcpServerId.value = integration.mcpServerId
    showMcpConfigModal.value = true
  } else if (integration.configId === 'codex') {
    showCodexConfigModal.value = true
  } else if (integration.category === 'ai-models' && integration.configId) {
    activeProviderId.value = integration.configId
    showProviderConfigModal.value = true
  } else if (integration.configurable) {
    return openDynamicModal(integration)
  }
}

async function handleUninstall(integration: Integration) {
  try {
    if (integration.mcpServerId) {
      if (!window.confirm('Delete this MCP server and its associated permissions?')) return
      await mutations.deleteMcp(integration.mcpServerId)
      return loadMcpServers()
    } else if (integration.configId === 'codex') {
      if (!window.confirm('Disconnect the installation Codex account?')) return
      await mutations.disconnectCodex()
    } else if (integration.configId) {
      await mutations.updateProvider({
        kind: providerKind(integration.category),
        provider: integration.configId,
        body: { enabled: false },
      })
    }
    await loadIntegrationStatus()
  } catch (error) {
    toasts.error('Could not remove integration', errorMessage(error, 'Try again.'))
  }
}

function openAddMcpServer() {
  activeMcpServerId.value = undefined
  showMcpConfigModal.value = true
}
</script>
