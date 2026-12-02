<template>
  <div
    :class="[
      !compact && 'border-t border-neutral-200 dark:border-neutral-800',
      'transition-colors duration-150',
      compact ? '' : sizeConfig[size].padding,
      collapsed && !compact && 'px-2'
    ]"
  >
      <DropdownMenu v-if="collapsed" :items="dropdownItems">
        <button
          aria-label="User menu"
          :class="[
            'w-full flex items-center rounded-xl transition-all duration-150 cursor-pointer outline-none group relative overflow-hidden',
            sizeConfig[size].trigger,
            'justify-center p-2',
            'hover:bg-white/80 dark:hover:bg-white/[0.08]',
            'focus-visible:ring-1 focus-visible:ring-neutral-400'
          ]"
        >
          <!-- User avatar -->
          <div
            :class="[
              'relative shrink-0',
              sizeConfig[size].avatar
            ]"
          >
            <div
              v-if="!currentUser.avatar"
              :class="[
                'w-full h-full rounded-full flex items-center justify-center text-white font-medium bg-gradient-to-br from-indigo-500 to-violet-600 shadow-sm',
                sizeConfig[size].avatarText
              ]"
            >
              {{ getInitials(currentUser.name) }}
            </div>
            <img
              v-else
              :src="currentUser.avatar"
              :alt="currentUser.name"
              :class="[
                'w-full h-full rounded-full object-cover ring-2 ring-white/80 dark:ring-neutral-700'
              ]"
            />
            <span
              :class="[
                'absolute rounded-full ring-2 ring-white dark:ring-neutral-950',
                statusColors[userStatusValue],
                sizeConfig[size].statusIndicator
              ]"
            />
          </div>
        </button>
      </DropdownMenu>

    <DropdownMenu v-else :items="dropdownItems">
      <button
        aria-label="User menu"
        :class="[
          'flex items-center rounded-xl transition-all duration-150 cursor-pointer outline-none group relative overflow-hidden',
          compact ? 'gap-1.5 p-1.5' : ['w-full', sizeConfig[size].trigger],
          'hover:bg-neutral-200 dark:hover:bg-neutral-800',
          'focus-visible:ring-1 focus-visible:ring-neutral-400'
        ]"
      >
        <!-- User avatar -->
        <div
          :class="[
            'relative shrink-0',
            compact ? 'w-6 h-6' : sizeConfig[size].avatar
          ]"
        >
          <div
            v-if="!currentUser.avatar"
            :class="[
              'w-full h-full rounded-full flex items-center justify-center text-white font-medium bg-gradient-to-br from-indigo-500 to-violet-600 shadow-sm',
              compact ? 'text-[10px]' : sizeConfig[size].avatarText
            ]"
          >
            {{ getInitials(currentUser.name) }}
          </div>
          <img
            v-else
            :src="currentUser.avatar"
            :alt="currentUser.name"
            class="w-full h-full rounded-full object-cover ring-2 ring-white/80 dark:ring-neutral-700"
          />
          <span
            :class="[
              'absolute rounded-full ring-2 ring-white dark:ring-neutral-950',
              statusColors[userStatusValue],
              compact ? 'w-1.5 h-1.5 -bottom-px -right-px' : sizeConfig[size].statusIndicator
            ]"
          />
        </div>

        <!-- Compact: first name only -->
        <template v-if="compact">
          <span class="text-xs font-medium text-neutral-700 dark:text-neutral-300 truncate max-w-[4rem]">
            {{ currentUser.name.split(' ')[0] }}
          </span>
        </template>

        <!-- Full: name + email + badge -->
        <template v-else>
          <div class="flex-1 text-left min-w-0 ml-2.5">
            <div class="flex items-center gap-1.5">
              <p :class="['font-semibold truncate text-neutral-900 dark:text-white leading-tight', sizeConfig[size].name]">
                {{ currentUser.name }}
              </p>
              <span
                v-if="userRoleValue === 'admin'"
                class="shrink-0 px-1 py-px text-[9px] font-semibold uppercase tracking-wider bg-indigo-100 dark:bg-indigo-500/15 text-indigo-600 dark:text-indigo-400 rounded"
              >
                Admin
              </span>
            </div>
            <p :class="['text-neutral-500 dark:text-neutral-400 truncate leading-tight mt-0.5', sizeConfig[size].status]">
              {{ currentUser.email || statusLabels[userStatusValue] }}
            </p>
          </div>

          <!-- Dropdown chevron -->
          <Icon
            name="ph:caret-up-down"
            class="w-3.5 h-3.5 text-neutral-400 dark:text-neutral-500 shrink-0 transition-colors duration-150 group-hover:text-neutral-600 dark:group-hover:text-neutral-300"
          />
        </template>
      </button>
    </DropdownMenu>

    <!-- Sign Out Confirmation Dialog -->
    <ConfirmDialog
      v-model:open="confirmDialogOpen"
      title="Sign out"
      description="Are you sure you want to sign out? You will need to sign in again to access your workspace."
      confirm-label="Sign out"
      cancel-label="Cancel"
      variant="danger"
      :loading="confirmDialogLoading"
      @confirm="handleSignOut"
      
    />

  </div>
</template>

<script setup lang="ts">
import { ref, computed } from 'vue'
import { useRouter } from 'vue-router'
import ConfirmDialog from '@/components/shared/ConfirmDialog.vue'
import Icon from '@/components/shared/Icon.vue'
import DropdownMenu from '@/components/shared/DropdownMenu.vue'
import { useColorMode } from '@/composables/useColorMode'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useAuthActions } from '@/session/useAuthActions'
import { legacyHref, navigateToArea } from './nav'

// Types
type UserMenuSize = 'sm' | 'md' | 'lg'
type UserStatus = 'online' | 'away' | 'busy' | 'offline'
type UserRole = 'admin' | 'member' | 'guest'

interface UserMenuSizeConfig {
  padding: string
  trigger: string
  avatar: string
  avatarText: string
  statusIndicator: string
  name: string
  status: string
  dropdown: string
}

interface User {
  name: string
  email?: string
  avatar?: string
}

// Props
const props = withDefaults(defineProps<{
  size?: UserMenuSize
  collapsed?: boolean
  compact?: boolean
  userStatus?: UserStatus
  userRole?: UserRole
  user?: User
}>(), {
  size: 'md',
  collapsed: false,
  compact: false,
  userStatus: 'offline',
  userRole: 'member',
  user: () => ({ name: 'User' }),
})

// Size configuration
const sizeConfig: Record<UserMenuSize, UserMenuSizeConfig> = {
  sm: {
    padding: 'p-3',
    trigger: 'gap-2 p-2',
    avatar: 'w-7 h-7',
    avatarText: 'text-xs',
    statusIndicator: 'w-2 h-2 -bottom-0.5 -right-0.5',
    name: 'text-xs',
    status: 'text-[10px]',
    dropdown: 'min-w-52 p-1.5',
  },
  md: {
    padding: 'p-4',
    trigger: 'gap-3 p-2',
    avatar: 'w-9 h-9',
    avatarText: 'text-sm',
    statusIndicator: 'w-2.5 h-2.5 -bottom-0.5 -right-0.5',
    name: 'text-sm',
    status: 'text-xs',
    dropdown: 'min-w-56 p-1.5',
  },
  lg: {
    padding: 'p-5',
    trigger: 'gap-3 p-3',
    avatar: 'w-11 h-11',
    avatarText: 'text-base',
    statusIndicator: 'w-3 h-3 -bottom-0.5 -right-0.5',
    name: 'text-base',
    status: 'text-sm',
    dropdown: 'min-w-64 p-2',
  },
}

// Status configuration
const statusColors: Record<UserStatus, string> = {
  online: 'bg-green-500',
  away: 'bg-amber-500',
  busy: 'bg-red-500',
  offline: 'bg-neutral-400',
}

const statusLabels: Record<UserStatus, string> = {
  online: 'Online',
  away: 'Away',
  busy: 'Busy',
  offline: 'Offline',
}

const { isDark, toggleDark } = useColorMode()
const { workspace, isAdmin } = useCurrentWorkspace()
const { signedOut } = useAuthActions()
const router = useRouter()
const toast = useToast()
const currentUser = computed(() => props.user)
const userStatusValue = computed(() => props.userStatus)
const userRoleValue = computed(() => props.userRole)
const confirmDialogOpen = ref(false)
const confirmDialogLoading = ref(false)

// Dropdown items for UDropdownMenu
const dropdownItems = computed(() => [
  [
    { label: 'Profile', icon: 'ph:user', click: () => {
      if (workspace.value) window.location.assign(legacyHref(workspace.value.slug, 'profile'))
    } },
    ...(isAdmin.value ? [{ label: 'Settings', icon: 'ph:gear-six', click: () => {
      if (workspace.value) navigateToArea(router, 'settings', workspace.value.slug)
    } }] : []),
  ],
  // Theme toggle
  [{
    label: isDark.value ? 'Light mode' : 'Dark mode',
    icon: isDark.value ? 'ph:sun-fill' : 'ph:moon-fill',
    click: toggleDark,
  }],
  // Sign out
  [{
    label: 'Sign out',
    icon: 'ph:sign-out',
    color: 'error' as const,
    click: () => { confirmDialogOpen.value = true },
  }],
])

// Methods
const getInitials = (name: string): string => {
  return name
    .split(' ')
    .map((n) => n[0])
    .join('')
    .toUpperCase()
    .slice(0, 2)
}

async function handleSignOut() {
  confirmDialogLoading.value = true
  try {
    await signedOut()
  } catch (error) {
    toast.error('Sign out failed', error instanceof Error ? error.message : 'Please try again.')
  } finally {
    confirmDialogLoading.value = false
  }
}
</script>
