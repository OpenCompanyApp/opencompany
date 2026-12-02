<script setup lang="ts">
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import Settings from './Settings.vue'

const { id, isAdmin } = useCurrentWorkspace()
</script>

<template>
  <!-- Reset drafts and command confirmation state on workspace changes. -->
  <Settings v-if="id && isAdmin" :key="id" />
  <div v-else class="mx-auto max-w-5xl p-4 md:p-6">
    <h1 class="text-xl font-semibold">Settings</h1>
    <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">Workspace admin access is required.</p>
  </div>
</template>
