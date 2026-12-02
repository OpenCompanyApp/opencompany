<template>
  <div class="min-h-screen flex items-center justify-center bg-neutral-50 dark:bg-neutral-950 px-4">
    <div class="w-full max-w-md">
      <!-- Preview icon -->
      <div class="flex justify-center mb-8">
        <WorkspaceIcon :icon="form.values.icon" :color="form.values.color" size="lg" />
      </div>

      <div class="bg-white dark:bg-neutral-900 rounded-xl border border-neutral-200 dark:border-neutral-800 shadow-sm p-6">
        <h1 class="text-xl font-semibold text-neutral-900 dark:text-white text-center mb-1">
          Create your workspace
        </h1>
        <p class="text-sm text-neutral-500 dark:text-neutral-400 text-center mb-6">
          Set up your team's workspace to get started.
        </p>

        <form @submit.prevent="handleSubmit" class="space-y-4">
          <div>
            <label for="workspace-name" class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
              Workspace name
            </label>
            <input
              id="workspace-name"
              v-model="form.values.name"
              type="text"
              placeholder="e.g., Acme Corp"
              class="w-full px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
              autofocus
              @input="generateSlug"
            />
          </div>

          <!-- Icon & Color picker -->
          <div>
            <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-2">
              Icon & color
            </label>
            <div class="space-y-3">
              <!-- Color palette -->
              <div class="flex items-center gap-2">
                <button
                  v-for="c in colorOptions"
                  :key="c.name"
                  :aria-label="c.name"
                  :aria-pressed="form.values.color === c.name"
                  type="button"
                  :class="[
                    'w-6 h-6 rounded-full transition-transform',
                    c.bg,
                    form.values.color === c.name ? 'ring-2 ring-offset-2 ring-offset-white dark:ring-offset-neutral-900 ring-neutral-900 dark:ring-white scale-110' : 'hover:scale-110'
                  ]"
                  @click="form.values.color = c.name"
                />
              </div>

              <!-- Icon grid -->
              <div class="flex flex-wrap gap-1">
                <button
                  v-for="ic in iconOptions"
                  :key="ic"
                  :aria-label="ic"
                  :aria-pressed="form.values.icon === ic"
                  type="button"
                  :class="[
                    'p-2 rounded-lg transition-colors',
                    form.values.icon === ic
                      ? 'bg-neutral-200 dark:bg-neutral-700 text-neutral-900 dark:text-white'
                      : 'text-neutral-500 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800'
                  ]"
                  @click="form.values.icon = ic"
                >
                  <Icon :name="ic" class="w-5 h-5" />
                </button>
              </div>
            </div>
          </div>

          <div>
            <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
              URL slug
            </label>
            <div class="flex items-center gap-0">
              <span class="px-3 py-2 bg-neutral-100 dark:bg-neutral-800 border border-r-0 border-neutral-200 dark:border-neutral-700 rounded-l-lg text-sm text-neutral-500 dark:text-neutral-400">
                /w/
              </span>
              <input
                v-model="form.values.slug"
                type="text"
                placeholder="acme-corp"
                class="flex-1 px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-r-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
              />
            </div>
          </div>

          <div v-if="form.message.value || Object.keys(form.errors).length" role="alert" class="text-sm text-red-600 dark:text-red-400">
            {{ form.message.value || Object.values(form.errors).join(' ') }}
          </div>

          <button
            type="submit"
            :disabled="!form.values.name.trim() || !form.values.slug.trim() || form.processing.value"
            class="w-full px-4 py-2.5 text-sm font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {{ form.processing.value ? 'Creating...' : 'Create Workspace' }}
          </button>
        </form>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import WorkspaceIcon from '@/components/shared/WorkspaceIcon.vue'
import { requireData } from '@/api/client'
import { useApiForm } from '@/api/useApiForm'
import { useRuntime } from '@/session/runtime'
import { useAuthActions } from '@/session/useAuthActions'
import { workspaceLanding } from '@/session/guards'

const router = useRouter()
const { api } = useRuntime()
const { refreshMemberships } = useAuthActions()
const form = useApiForm({ name: '', slug: '', icon: 'ph:buildings', color: 'blue' })

const colorOptions = [
  { name: 'neutral', bg: 'bg-neutral-500' },
  { name: 'blue', bg: 'bg-blue-500' },
  { name: 'green', bg: 'bg-green-500' },
  { name: 'yellow', bg: 'bg-yellow-500' },
  { name: 'orange', bg: 'bg-orange-500' },
  { name: 'red', bg: 'bg-red-500' },
  { name: 'purple', bg: 'bg-purple-500' },
  { name: 'pink', bg: 'bg-pink-500' },
]

const iconOptions = [
  'ph:buildings',
  'ph:rocket',
  'ph:lightning',
  'ph:star',
  'ph:diamond',
  'ph:cube',
  'ph:hexagon',
  'ph:globe',
  'ph:atom',
  'ph:crown',
  'ph:shield-check',
  'ph:code',
  'ph:palette',
  'ph:tree',
  'ph:mountains',
  'ph:coffee',
  'ph:fire',
  'ph:sparkle',
  'ph:heart',
  'ph:puzzle-piece',
]

const generateSlug = () => {
  form.values.slug = form.values.name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '')
}

function handleSubmit() {
  return form.submit(async body => {
    const workspace = requireData(await api.POST('/workspaces', {
      body: { ...body, name: body.name.trim(), slug: body.slug.trim() },
    }))
    await refreshMemberships()
    await router.replace(workspaceLanding(workspace.slug))
  })
}
</script>
