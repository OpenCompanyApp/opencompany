<template>
  <Modal
    :open="open"
    title="New Direct Message"
    size="md"
    @update:open="emit('update:open', $event)"
  >
    <div class="space-y-4">
      <!-- Search Users -->
      <div>
        <label class="mb-2 block text-sm font-medium text-neutral-700 dark:text-neutral-200">Select a person</label>
        <div class="relative">
          <Icon name="ph:magnifying-glass" class="absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-neutral-400 dark:text-neutral-500" />
          <input
            ref="searchInputRef"
            v-model="search"
            type="text"
            placeholder="Search by name..."
            class="w-full rounded-lg border border-neutral-200 bg-white py-2 pl-9 pr-4 text-sm text-neutral-950 outline-none placeholder:text-neutral-400 focus:border-neutral-400 focus:ring-2 focus:ring-neutral-900/10 dark:border-neutral-700 dark:bg-neutral-900 dark:text-white dark:placeholder:text-neutral-500 dark:focus:border-neutral-500 dark:focus:ring-neutral-100/10"
          >
        </div>
      </div>

      <!-- User List -->
      <div class="-mx-2 max-h-64 overflow-y-auto px-2">
        <div v-if="loading" class="space-y-2 py-2">
          <div v-for="i in 4" :key="i" class="flex items-center gap-3 p-2 animate-pulse">
            <div class="h-8 w-8 rounded-full bg-neutral-200 dark:bg-neutral-700" />
            <div class="h-4 flex-1 rounded bg-neutral-200 dark:bg-neutral-700" />
          </div>
        </div>

        <div v-else-if="filteredUsers.length > 0" class="space-y-0.5">
          <button
            v-for="user in filteredUsers"
            :key="user.id"
            type="button"
            class="flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left transition-colors hover:bg-neutral-100 dark:hover:bg-neutral-800"
            :disabled="creating"
            @click="startDm(user)"
          >
            <div
              class="flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-sm font-medium"
              :class="user.type === 'agent' ? 'bg-purple-600 text-white' : 'bg-blue-600 text-white'"
            >
              {{ user.name.charAt(0).toUpperCase() }}
            </div>
            <div class="flex-1 min-w-0">
              <p class="truncate text-sm font-medium text-neutral-900 dark:text-white">{{ user.name }}</p>
              <p class="text-xs capitalize text-neutral-500 dark:text-neutral-400">{{ user.type }}</p>
            </div>
          </button>
        </div>

        <div v-else class="py-8 text-center">
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ search ? 'No users found' : 'No users available' }}
          </p>
        </div>
      </div>
    </div>
    <p v-if="isError || submitError" role="alert" class="mt-2 text-sm text-red-600 dark:text-red-400">{{ submitError || 'People could not be loaded.' }}</p>
  </Modal>
</template>

<script setup lang="ts">
import { ref, computed, watch, nextTick } from 'vue'
import { useSession } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useChatParticipants } from '@/areas/chat/queries'
import { useOpenChatDm } from '@/areas/chat/mutations'
import { asUser } from '@/areas/chat/types'
import Icon from '@/components/shared/Icon.vue'
import Modal from '@/components/shared/Modal.vue'
import type { User } from '@/areas/chat/types'

const props = defineProps<{
  open: boolean
}>()

const emit = defineEmits<{
  'update:open': [value: boolean]
  'dm-created': [channelId: string]
}>()

const { data: session } = useSession()
const { id } = useCurrentWorkspace()
const currentUserId = computed(() => session.value?.user.id)
const { data: participants, isPending: loading, isError } = useChatParticipants(id)
const { mutateAsync: openDm, isPending: creating } = useOpenChatDm()
const submitError = ref('')

const search = ref('')
const allUsers = computed(() => (participants.value ?? []).map(asUser))
const searchInputRef = ref<HTMLInputElement>()

const filteredUsers = computed(() => {
  // Exclude current user
  let users = allUsers.value.filter(u => u.id !== currentUserId.value)
  if (search.value) {
    const query = search.value.toLowerCase()
    users = users.filter(u => u.name.toLowerCase().includes(query))
  }
  return users
})

watch(() => props.open, (isOpen) => {
  if (isOpen) {
    search.value = ''
    submitError.value = ''
    nextTick(() => searchInputRef.value?.focus())
  }
}, { immediate: true })

async function startDm(user: User) {
  if (creating.value || !id.value) return
  submitError.value = ''
  try {
    const channel = await openDm({ workspace: id.value, participant: user.id })
    emit('dm-created', channel.id)
    emit('update:open', false)
  } catch (error) {
    submitError.value = error instanceof Error ? error.message : 'Conversation could not be opened.'
  }
}
</script>
