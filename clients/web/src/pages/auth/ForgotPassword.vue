<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { ref } from 'vue'

const { api } = useRuntime()

const status = ref('')
const form = useApiForm({ email: '' })

function submit() {
    return form.submit(async body => {
        await api.POST('/auth/password/forgot', { body, parseAs: 'text' })
        status.value = 'If an account exists for that email, a password reset link has been sent.'
    })
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-2">
      Forgot password?
    </h1>

    <p class="text-sm text-neutral-600 dark:text-neutral-400 mb-6">
      No problem. Enter your email and we'll send you a reset link.
    </p>

    <div v-if="status" class="mb-4 text-sm font-medium text-green-600 dark:text-green-400">
      {{ status }}
    </div>

    <form @submit.prevent="submit" class="space-y-4">
      <Input
        v-model="form.values.email"
        type="email"
        label="Email"
        :error="form.errors.email"
        autofocus
        autocomplete="username"
      />

      <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Send reset link
      </Button>
    </form>

    <template #footer>
      <RouterLink :to="{ name: 'login' }" class="text-neutral-900 dark:text-white hover:underline">
        Back to login
      </RouterLink>
    </template>
  </GuestLayout>
</template>
