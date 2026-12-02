<script setup lang="ts">
import { TooltipProvider } from 'reka-ui'
import AppToast from '@/components/shared/AppToast.vue'
</script>

<template>
  <TooltipProvider :delay-duration="300">
    <RouterView />
    <AppToast />
  </TooltipProvider>
</template>
