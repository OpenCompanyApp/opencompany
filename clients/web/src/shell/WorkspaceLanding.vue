<script setup lang="ts">
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { legacyHref } from './nav'

const { workspace } = useCurrentWorkspace()
</script>

<template>
  <!-- Temporary shell landing page until the Chat area owns the workspace entry. -->
  <div v-if="workspace" class="grid h-full place-items-center px-6 text-center">
    <div>
      <h1 class="text-xl font-semibold">{{ workspace.name }}</h1>
      <a :href="legacyHref(workspace.slug, 'chat')" class="mt-4 inline-block text-sm underline">Open chat</a>
    </div>
  </div>
</template>
