<script setup lang="ts">
import TablesPage from './TablesPage.vue'
</script>

<template>
  <RouterView v-slot="{ Component }">
    <component :is="Component" v-if="Component" />
    <TablesPage v-else />
  </RouterView>
</template>
