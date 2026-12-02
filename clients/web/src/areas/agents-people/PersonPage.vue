<script setup lang="ts">
import { computed, watch } from 'vue'
import { useRouter } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import Skeleton from '@/components/shared/Skeleton.vue'
import { ApiError } from '@/api/errors'
import { useSession } from '@/session/runtime'
import { useAreaLinks } from './navigation'
import { useAgentRecord, usePerson } from './queries'

const props = defineProps<{ id: string }>()
const router = useRouter()
const { agentUrl, messageUrl } = useAreaLinks()
const { data: session } = useSession()
const profile = usePerson(() => props.id)
const { data: person, isPending: loading, error } = profile
const missing = computed(() => error.value instanceof ApiError && error.value.status === 404)
// Old links can use the profile URL for either kind of participant.
const agent = useAgentRecord(() => props.id, missing)
const resolvingAgent = computed(() => missing.value && agent.isPending.value)
watch(agent.data, value => {
  if (value) void router.replace(agentUrl(value.id))
})
</script>

<template>
  <div class="min-h-full bg-white p-4 dark:bg-neutral-900 sm:p-6">
    <div class="mx-auto max-w-4xl">
      <button
        type="button"
        class="mb-6 flex items-center gap-2 text-sm text-neutral-500 transition-colors hover:text-neutral-900 dark:text-neutral-300 dark:hover:text-white"
        @click="router.back()"
      >
        <Icon name="ph:arrow-left" class="h-4 w-4" />
        Back
      </button>

      <div v-if="loading || resolvingAgent" class="space-y-6">
        <Skeleton preset="avatar-text" />
        <Skeleton custom-class="h-40 rounded-xl" />
      </div>
      <div v-else-if="person" class="mb-6 rounded-xl border border-neutral-200 bg-neutral-50 p-4 dark:border-neutral-700 dark:bg-neutral-800 sm:p-6">
        <div class="flex items-start gap-4 sm:gap-6">
          <img v-if="person.avatar_url" :src="person.avatar_url" :alt="person.name" class="h-16 w-16 shrink-0 rounded-full object-cover sm:h-20 sm:w-20">
          <div v-else class="flex h-16 w-16 shrink-0 items-center justify-center rounded-full bg-blue-500 text-2xl font-bold text-white sm:h-20 sm:w-20">
            {{ person.name.charAt(0) }}
          </div>
          <div class="min-w-0 flex-1">
            <h1 class="mb-2 break-words text-2xl font-bold text-neutral-900 dark:text-white">{{ person.name }}</h1>
            <p v-if="person.email" class="mb-2 break-words text-sm text-neutral-500 dark:text-neutral-300">{{ person.email }}</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-300">
              <Icon name="ph:user" class="mr-1 inline h-4 w-4" />
              Human Team Member
            </p>
            <a
              v-if="person.id !== session?.user.id"
              :href="messageUrl(person.id)"
              class="mt-2 inline-flex items-center gap-2 rounded-lg border border-neutral-200 bg-neutral-50 px-3 py-1.5 text-sm font-medium text-neutral-900 transition-colors hover:bg-white dark:border-neutral-600 dark:bg-neutral-700 dark:text-white dark:hover:bg-neutral-600"
            >
              <Icon name="ph:chat-circle" class="h-4 w-4" />
              Send Message
            </a>
          </div>
        </div>
      </div>
      <div v-else-if="!agent.data.value" class="py-20 text-center">
        <Icon name="ph:user" class="mx-auto mb-3 h-12 w-12 text-neutral-300 dark:text-neutral-600" />
        <h2 class="mb-1 text-lg font-semibold text-neutral-900 dark:text-white">{{ missing ? 'Profile not found' : 'Could not load profile' }}</h2>
        <p v-if="!missing" role="alert" class="text-sm text-neutral-500 dark:text-neutral-400">{{ error?.message }}</p>
        <button v-if="!missing" type="button" class="mt-3 underline" @click="profile.refetch()">Retry</button>
      </div>
    </div>
  </div>
</template>
