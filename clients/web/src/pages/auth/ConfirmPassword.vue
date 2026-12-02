<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { useRoute, useRouter } from 'vue-router'
import { safeRedirect } from '@/session/guards'

const { api } = useRuntime()

const route = useRoute()
const router = useRouter()
const form = useApiForm({ password: '' })

async function submit() {
    await form.submit(async body => {
        await api.POST('/auth/password/confirm', { body })
        await router.replace(safeRedirect(route.query.redirect) ?? { name: 'home' })
    })
    form.reset('password')
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-2">
      Confirm password
    </h1>

    <p class="text-sm text-neutral-600 dark:text-neutral-400 mb-6">
      This is a secure area. Please confirm your password before continuing.
    </p>

    <form @submit.prevent="submit" class="space-y-4">
      <Input
        v-model="form.values.password"
        type="password"
        label="Password"
        :error="form.errors.password"
        autofocus
        autocomplete="current-password"
      />

      <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Confirm
      </Button>
    </form>
  </GuestLayout>
</template>
