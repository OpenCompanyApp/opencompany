<template>
  <div class="h-full overflow-hidden flex flex-col">
      <div class="max-w-5xl mx-auto w-full p-4 md:p-6 flex flex-col flex-1 min-h-0">
        <!-- Header -->
        <header class="mb-4 md:mb-6 shrink-0">
          <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">Profile</h1>
          <p class="text-sm text-neutral-500 dark:text-neutral-400 mt-1">
            Manage your account settings and preferences
          </p>
        </header>

        <!-- Mobile Nav -->
        <div class="flex gap-1.5 overflow-x-auto pb-3 -mx-4 px-4 md:hidden shrink-0" style="-ms-overflow-style: none; scrollbar-width: none; -webkit-overflow-scrolling: touch;">
          <button
            v-for="section in sections"
            :key="'mobile-' + section.id"
            type="button"
            :class="[
              'flex items-center gap-1.5 px-3 py-1.5 rounded-full text-xs font-medium transition-colors whitespace-nowrap shrink-0',
              activeSection === section.id
                ? section.id === 'danger' ? 'bg-red-600 text-white' : 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                : section.id === 'danger' ? 'bg-red-50 dark:bg-red-900/20 text-red-600 dark:text-red-400' : 'bg-neutral-100 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400',
            ]"
            @click="activeSection = section.id"
          >
            <Icon :name="section.icon" class="w-3.5 h-3.5" />
            {{ section.name }}
          </button>
        </div>

        <!-- Sidebar + Content -->
        <div class="flex flex-col md:flex-row gap-4 md:gap-6 flex-1 min-h-0">
          <!-- Desktop Sidebar -->
          <nav class="hidden md:flex w-52 shrink-0 flex-col gap-1">
            <button
              v-for="section in sections.filter(s => s.id !== 'danger')"
              :key="section.id"
              type="button"
              :class="[
                'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
                activeSection === section.id
                  ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900'
                  : 'text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800',
              ]"
              @click="activeSection = section.id"
            >
              <Icon :name="section.icon" class="w-4 h-4" />
              {{ section.name }}
            </button>

            <!-- Divider -->
            <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />

            <!-- Danger Zone -->
            <button
              type="button"
              :class="[
                'flex items-center gap-2 px-3 py-1.5 rounded-md text-xs font-medium transition-colors text-left w-full',
                activeSection === 'danger'
                  ? 'bg-red-600 text-white'
                  : 'text-red-500 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-900/20',
              ]"
              @click="activeSection = 'danger'"
            >
              <Icon name="ph:warning" class="w-4 h-4" />
              Danger Zone
            </button>
          </nav>

          <!-- Main Content -->
          <div class="flex-1 min-w-0 overflow-y-auto">
            <Skeleton v-if="!user" class="h-48 w-full" />
            <!-- Profile Information -->
            <template v-else-if="activeSection === 'profile'">
              <SettingsSection title="Profile Information" icon="ph:user" description="Update your account's profile information and email address.">
                <form id="account-profile-form" @submit.prevent="submitProfile" class="space-y-4">
                  <p v-if="profileForm.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ profileForm.message.value }}</p>
                  <SettingsField label="Name" for="profile-name" :error="profileForm.errors.name">
                    <input id="profile-name"
                      v-model="profileForm.values.name"
                      type="text"
                      class="settings-input"
                      placeholder="Your name"
                      autocomplete="name"
                    />
                  </SettingsField>

                  <SettingsField label="Email" for="profile-email" :error="profileForm.errors.email">
                    <input id="profile-email"
                      v-model="profileForm.values.email"
                      type="email"
                      class="settings-input"
                      placeholder="your@email.com"
                      autocomplete="username"
                    />
                  </SettingsField>

                  <div v-if="!user.email_verified_at" class="text-sm">
                    <p class="text-neutral-600 dark:text-neutral-400">
                      Your email address is unverified.
                      <button
                        type="button"
                        :disabled="verificationForm.processing.value"
                        @click="resendVerification"
                        class="text-neutral-900 dark:text-white underline hover:no-underline"
                      >
                        Click here to re-send the verification email.
                      </button>
                    </p>
                    <p
                      v-show="verificationSent"
                      class="mt-2 font-medium text-green-600 dark:text-green-400"
                    >
                      A new verification link has been sent to your email address.
                    </p>
                    <p v-if="verificationForm.message.value" role="alert" class="mt-2 text-red-600">{{ verificationForm.message.value }}</p>
                  </div>
                </form>

                <template #actions>
                  <SaveButton :saving="profileForm.processing.value" :saved="profileSaved" form="account-profile-form" />
                </template>
              </SettingsSection>
            </template>

            <!-- Password -->
            <template v-if="activeSection === 'password'">
              <SettingsSection title="Update Password" icon="ph:lock" description="Ensure your account is using a long, random password to stay secure.">
                <form id="account-password-form" @submit.prevent="submitPassword" class="space-y-4">
                  <p v-if="passwordForm.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ passwordForm.message.value }}</p>
                  <SettingsField label="Current Password" for="current-password" :error="passwordForm.errors.current_password">
                    <input id="current-password"
                      ref="currentPasswordInput"
                      v-model="passwordForm.values.current_password"
                      type="password"
                      class="settings-input"
                      placeholder="Current password"
                      autocomplete="current-password"
                    />
                  </SettingsField>

                  <SettingsField label="New Password" for="new-password" :error="passwordForm.errors.password">
                    <input id="new-password"
                      ref="passwordInput"
                      v-model="passwordForm.values.password"
                      type="password"
                      class="settings-input"
                      placeholder="New password"
                      autocomplete="new-password"
                    />
                  </SettingsField>

                  <SettingsField label="Confirm Password" for="confirm-password" :error="passwordForm.errors.password_confirmation">
                    <input id="confirm-password"
                      v-model="passwordForm.values.password_confirmation"
                      type="password"
                      class="settings-input"
                      placeholder="Confirm new password"
                      autocomplete="new-password"
                    />
                  </SettingsField>
                </form>

                <template #actions>
                  <SaveButton :saving="passwordForm.processing.value" :saved="passwordSaved" form="account-password-form" />
                </template>
              </SettingsSection>
            </template>

            <!-- Appearance -->
            <template v-if="activeSection === 'appearance'">
              <SettingsSection title="Appearance" icon="ph:palette" description="Customize how the application looks.">
                <SettingsField label="Theme" description="Select your preferred color scheme">
                  <div class="flex gap-2">
                    <button
                      v-for="option in themeOptions"
                      :key="option.value"
                      type="button"
                      :class="[
                        'flex items-center gap-2 px-4 py-2.5 rounded-xl border text-sm font-medium transition-colors',
                        colorMode === option.value
                          ? 'bg-neutral-900 dark:bg-white text-white dark:text-neutral-900 border-neutral-900 dark:border-white'
                          : 'bg-neutral-50 dark:bg-neutral-800 text-neutral-600 dark:text-neutral-400 border-neutral-200 dark:border-neutral-700 hover:border-neutral-300 dark:hover:border-neutral-600',
                      ]"
                      @click="setColorMode(option.value)"
                    >
                      <Icon :name="option.icon" class="w-4 h-4" />
                      {{ option.label }}
                    </button>
                  </div>
                </SettingsField>
              </SettingsSection>
            </template>

            <!-- Danger Zone -->
            <template v-if="activeSection === 'danger'">
              <SettingsSection title="Danger Zone" icon="ph:warning" variant="danger">
                <div class="space-y-3">
                  <div class="flex items-center justify-between py-2">
                    <div>
                      <p class="text-sm font-medium text-neutral-900 dark:text-white">Delete Account</p>
                      <p class="text-xs text-neutral-500 dark:text-neutral-400 mt-0.5">
                        Permanently delete your account and all associated data. This action cannot be undone.
                      </p>
                    </div>
                    <button
                      type="button"
                      class="px-3 py-1.5 text-xs font-medium rounded-md text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-900/20 transition-colors duration-150 shrink-0"
                      @click="openDeletionModal"
                    >
                      Delete Account
                    </button>
                  </div>
                </div>
              </SettingsSection>
            </template>
          </div>
        </div>

        <!-- Delete Account Confirmation Modal -->
        <Modal
          v-model:open="confirmingDeletion"
          title="Are you sure you want to delete your account?"
          @close="closeDeletionModal"
        >
          <p class="text-sm text-neutral-600 dark:text-neutral-400">
              Once your account is deleted, all of its resources and data will be
              permanently deleted. Please enter your password to confirm you would
              like to permanently delete your account.
            </p>

            <div class="mt-4">
              <SettingsField label="Password" for="delete-password" :error="deleteForm.errors.password">
                <input id="delete-password"
                  ref="deletePasswordInput"
                  v-model="deleteForm.values.password"
                  type="password"
                  class="settings-input"
                  placeholder="Enter your password"
                  @keyup.enter="deleteAccount"
                />
              </SettingsField>
            </div>
            <p v-if="deleteForm.message.value" role="alert" class="mt-2 text-sm text-red-600">{{ deleteForm.message.value }}</p>

          <template #footer>
            <div class="flex justify-end gap-2">
              <button
                type="button"
                class="px-3 py-1.5 text-sm rounded-md text-neutral-600 dark:text-neutral-400 hover:bg-neutral-100 dark:hover:bg-neutral-800"
                @click="closeDeletionModal"
              >
                Cancel
              </button>
              <button
                type="button"
                class="px-3 py-1.5 text-sm font-medium rounded-md bg-red-600 text-white hover:bg-red-700"
                :disabled="deleteForm.processing.value"
                @click="deleteAccount"
              >
                <span v-if="deleteForm.processing.value" class="flex items-center gap-1">
                  <Icon name="ph:spinner" class="w-3.5 h-3.5 animate-spin" />
                  Deleting...
                </span>
                <span v-else>Delete Account</span>
              </button>
            </div>
          </template>
        </Modal>
      </div>
    </div>
</template>

<script setup lang="ts">
import { nextTick, onScopeDispose, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useApiForm } from '@/api/useApiForm'
import type { components } from '@/api/schema'
import { useSession } from '@/session/runtime'
import { useColorMode } from '@/composables/useColorMode'
import Icon from '@/components/shared/Icon.vue'
import Modal from '@/components/shared/Modal.vue'
import Skeleton from '@/components/shared/Skeleton.vue'
import SettingsSection from './components/SettingsSection.vue'
import SettingsField from './components/SettingsField.vue'
import SaveButton from './components/SaveButton.vue'
import { useAccountMutations } from './mutations'

const sections = [
  { id: 'profile', name: 'Profile', icon: 'ph:user' },
  { id: 'password', name: 'Password', icon: 'ph:lock' },
  { id: 'appearance', name: 'Appearance', icon: 'ph:palette' },
  { id: 'danger', name: 'Danger Zone', icon: 'ph:warning' },
]
const themeOptions = [
  { value: 'system', label: 'System', icon: 'ph:monitor' },
  { value: 'light', label: 'Light', icon: 'ph:sun' },
  { value: 'dark', label: 'Dark', icon: 'ph:moon' },
] as const

const router = useRouter()
const { data: session } = useSession()
const { colorMode, setColorMode } = useColorMode()
const { updateProfile, changePassword, sendVerification, removeAccount } = useAccountMutations()
const activeSection = ref('profile')
const user = ref<components['schemas']['User']>()
const profileForm = useApiForm({ name: '', email: '' })
const passwordForm = useApiForm({ current_password: '', password: '', password_confirmation: '' })
const verificationForm = useApiForm({})
const deleteForm = useApiForm({ password: '' })
const profileSaved = ref(false)
const passwordSaved = ref(false)
const verificationSent = ref(false)
const confirmingDeletion = ref(false)
const passwordInput = ref<HTMLInputElement | null>(null)
const currentPasswordInput = ref<HTMLInputElement | null>(null)
const deletePasswordInput = ref<HTMLInputElement | null>(null)
let profileTimer: ReturnType<typeof setTimeout> | undefined
let passwordTimer: ReturnType<typeof setTimeout> | undefined

watch(() => session.value?.user, next => {
  // A background session refresh must not overwrite edits in progress.
  if (!user.value || user.value.id !== next?.id) {
    profileForm.values.name = next?.name ?? ''
    profileForm.values.email = next?.email ?? ''
  }
  user.value = next
}, { immediate: true })

onScopeDispose(() => {
  clearTimeout(profileTimer)
  clearTimeout(passwordTimer)
})

function submitProfile() {
  return profileForm.submit(async body => {
    const saved = await updateProfile.mutateAsync(body)
    Object.assign(profileForm.values, { name: saved.name, email: saved.email })
    verificationSent.value = false
    profileSaved.value = true
    clearTimeout(profileTimer)
    profileTimer = setTimeout(() => { profileSaved.value = false }, 2000)
  })
}

async function submitPassword() {
  await passwordForm.submit(async body => {
    try { await changePassword.mutateAsync(body) } finally { changePassword.reset() }
    passwordForm.reset('current_password', 'password', 'password_confirmation')
    passwordSaved.value = true
    clearTimeout(passwordTimer)
    passwordTimer = setTimeout(() => { passwordSaved.value = false }, 2000)
  })

  if (passwordForm.errors.password) {
    passwordForm.reset('password', 'password_confirmation')
    passwordInput.value?.focus()
  }
  if (passwordForm.errors.current_password) {
    passwordForm.reset('current_password')
    currentPasswordInput.value?.focus()
  }
}

function resendVerification() {
  return verificationForm.submit(async () => {
    await sendVerification.mutateAsync()
    verificationSent.value = true
  })
}

async function deleteAccount() {
  await deleteForm.submit(async body => {
    try { await removeAccount.mutateAsync(body) } finally { removeAccount.reset() }
    closeDeletionModal()
    await router.replace({ name: 'login' })
  })
  deleteForm.reset('password')
  if (confirmingDeletion.value) deletePasswordInput.value?.focus()
}

function closeDeletionModal() {
  confirmingDeletion.value = false
  delete deleteForm.errors.password
  deleteForm.message.value = ''
  deleteForm.reset('password')
}

async function openDeletionModal() {
  confirmingDeletion.value = true
  await nextTick()
  deletePasswordInput.value?.focus()
}
</script>

<style scoped>
@reference "tailwindcss";

.settings-input {
  @apply w-full px-4 py-2.5 bg-neutral-50 dark:bg-neutral-800 border border-neutral-200 dark:border-neutral-700 rounded-xl text-neutral-900 dark:text-white focus:border-neutral-400 dark:focus:border-neutral-500 focus:ring-1 focus:ring-neutral-400 dark:focus:ring-neutral-500 outline-none transition-colors;
}
</style>
