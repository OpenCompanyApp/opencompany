<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { useRoute, useRouter } from 'vue-router'

const { api } = useRuntime()

const route = useRoute()
const router = useRouter()
const form = useApiForm({
    email: typeof route.query.email === 'string' ? route.query.email : '',
    password: '',
    password_confirmation: '',
    token: String(route.params.token),
})

async function submit() {
    await form.submit(async body => {
        await api.POST('/auth/password/reset', { body })
        await router.replace({ name: 'login', query: { reset: '1' } })
    })
    form.reset('password', 'password_confirmation')
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-6">
      Set new password
    </h1>

    <form @submit.prevent="submit" class="space-y-4">
      <Input
        v-model="form.values.email"
        type="email"
        label="Email"
        :error="form.errors.email"
        autofocus
        autocomplete="username"
      />

      <Input
        v-model="form.values.password"
        type="password"
        label="New password"
        :error="form.errors.password"
        autocomplete="new-password"
      />

      <Input
        v-model="form.values.password_confirmation"
        type="password"
        label="Confirm password"
        :error="form.errors.password_confirmation"
        autocomplete="new-password"
      />

      <p v-if="form.errors.token || form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.errors.token || form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Reset password
      </Button>
    </form>
  </GuestLayout>
</template>
