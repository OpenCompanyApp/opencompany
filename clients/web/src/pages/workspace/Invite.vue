<template>
  <div class="min-h-screen flex items-center justify-center bg-neutral-50 dark:bg-neutral-950 px-4">
    <div class="w-full max-w-md">
      <!-- Logo -->
      <div class="flex justify-center mb-8">
        <div class="w-12 h-12 rounded-xl bg-neutral-900 dark:bg-white flex items-center justify-center">
          <span class="text-white dark:text-neutral-900 font-bold text-xl">O</span>
        </div>
      </div>

      <div class="bg-white dark:bg-neutral-900 rounded-xl border border-neutral-200 dark:border-neutral-800 shadow-sm p-6">
        <p v-if="invitationQuery.isPending.value" role="status" class="text-center">Loading invitation…</p>
        <template v-else-if="!invitation">
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-3">Invitation unavailable</h1>
          <p role="alert" class="text-sm text-neutral-500 dark:text-neutral-400">{{ invitationQuery.error.value?.message }}</p>
          <RouterLink :to="{ name: 'home' }" class="mt-4 inline-block text-sm underline">Continue</RouterLink>
        </template>
        <template v-else>
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white text-center mb-1">
            You've been invited
          </h1>
          <p class="text-sm text-neutral-500 dark:text-neutral-400 text-center mb-6">
            <strong>{{ invitation.inviter.name }}</strong> invited you to join
            <strong>{{ invitation.workspace.name }}</strong> as a {{ invitation.role }}.
          </p>

          <!-- If user needs to create account -->
          <form v-if="needsAccount && invitation.email" @submit.prevent="handleAccept" class="space-y-4">
            <div>
              <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
                Your name
              </label>
              <input
                v-model="form.values.name"
                type="text"
                placeholder="Full name"
                class="w-full px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
                autofocus
              />
            </div>

            <div>
              <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
                Email
              </label>
              <input
                :value="invitation.email"
                type="email"
                disabled
                class="w-full px-3 py-2 bg-neutral-100 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-500 dark:text-neutral-400 cursor-not-allowed"
              />
            </div>

            <div>
              <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
                Password
              </label>
              <input
                v-model="form.values.password"
                type="password"
                placeholder="Choose a password"
                class="w-full px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
              />
            </div>

            <div>
              <label class="block text-sm font-medium text-neutral-700 dark:text-neutral-300 mb-1">
                Confirm password
              </label>
              <input
                v-model="form.values.password_confirmation"
                type="password"
                placeholder="Confirm password"
                class="w-full px-3 py-2 bg-white dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-lg text-neutral-900 dark:text-white placeholder:text-neutral-400 focus:outline-none focus:ring-2 focus:ring-neutral-900 dark:focus:ring-white"
              />
            </div>

            <div v-if="form.message.value || Object.keys(form.errors).length" role="alert" class="text-sm text-red-600 dark:text-red-400">
              {{ form.message.value || Object.values(form.errors).join(' ') }}
            </div>

            <button
              type="submit"
              :disabled="!form.values.name.trim() || !form.values.password || form.processing.value"
              class="w-full px-4 py-2.5 text-sm font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
            >
              {{ form.processing.value ? 'Joining...' : 'Create Account & Join' }}
            </button>
            <p class="text-center text-sm text-neutral-500 dark:text-neutral-400">
              Already have an account?
              <RouterLink :to="{ name: 'login', query: { redirect: route.fullPath } }" class="text-neutral-900 underline dark:text-white">
                Log in
              </RouterLink>
            </p>
          </form>

          <div v-else-if="needsAccount" class="text-center">
            <RouterLink :to="{ name: 'login', query: { redirect: route.fullPath } }" class="text-sm underline">Log in to accept</RouterLink>
          </div>

          <!-- If user is logged in -->
          <div v-else class="space-y-4">
            <div v-if="form.message.value || Object.keys(form.errors).length" role="alert" class="text-sm text-red-600 dark:text-red-400">
              {{ form.message.value || Object.values(form.errors).join(' ') }}
            </div>

            <button
              :disabled="form.processing.value"
              class="w-full px-4 py-2.5 text-sm font-medium bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 rounded-lg hover:bg-neutral-800 dark:hover:bg-neutral-100 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
              @click="handleAccept"
            >
              {{ form.processing.value ? 'Joining...' : 'Accept Invitation' }}
            </button>

            <button
              class="w-full px-4 py-2 text-sm font-medium text-neutral-500 dark:text-neutral-400 hover:text-neutral-900 dark:hover:text-white transition-colors"
              @click="handleDecline"
            >
              Decline
            </button>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useQuery } from '@tanstack/vue-query'
import { useRuntime, useSession } from '@/session/runtime'
import { useAuthActions } from '@/session/useAuthActions'
import { requireData } from '@/api/client'
import { useApiForm } from '@/api/useApiForm'

const route = useRoute()
const router = useRouter()
const { api } = useRuntime()
const { signedIn } = useAuthActions()
const { data: session } = useSession()
const needsAccount = computed(() => !session.value)
const token = computed(() => String(route.params.token))
const invitationQuery = useQuery({
  queryKey: computed(() => ['invitation', token.value]),
  queryFn: async ({ queryKey: [, token], signal }) =>
    requireData(await api.GET('/invitations/{token}', { params: { path: { token } }, signal })),
  retry: false,
})
const invitation = invitationQuery.data
const form = useApiForm({ name: '', password: '', password_confirmation: '' })

function handleAccept() {
  return form.submit(async body => {
    const result = requireData(await api.POST('/invitations/{token}/accept', {
      params: { path: { token: token.value } },
      ...(needsAccount.value ? { body } : {}),
    }))
    await signedIn(result.me, result.workspace.slug)
  })
}

function handleDecline() {
  return router.replace({ name: 'home' })
}
</script>
