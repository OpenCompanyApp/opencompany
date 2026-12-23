<script setup lang="ts">
import { useRoute } from 'vue-router'
import GuestLayout from './GuestLayout.vue'
import { interrupted } from '@/session/guards'

const route = useRoute()
</script>

<template>
  <GuestLayout>
    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">
      {{ route.name === 'not-found' ? 'Page not found' : 'Could not load OpenCompany' }}
    </h1>
    <template #footer>
      <RouterLink :to="interrupted(route) ?? { name: 'home' }" class="underline">
        {{ route.name === 'not-found' ? 'Go home' : 'Try again' }}
      </RouterLink>
    </template>
  </GuestLayout>
</template>
