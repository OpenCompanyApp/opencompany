<template>
  <Integrations v-if="id" :key="id" />
</template>

<script setup lang="ts">
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import Integrations from './Integrations.vue'

const { id } = useCurrentWorkspace()
</script>
