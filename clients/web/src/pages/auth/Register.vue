<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { requireData } from '@/api/client'
import { useAuthActions } from '@/session/useAuthActions'

const { api } = useRuntime()

const { signedIn } = useAuthActions()
const form = useApiForm({ name: '', email: '', password: '', password_confirmation: '' })

async function submit() {
    await form.submit(async body => {
        await signedIn(requireData(await api.POST('/auth/register', { body })))
    })
    form.reset('password', 'password_confirmation')
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-6">
      Create an account
    </h1>

    <form @submit.prevent="submit" class="space-y-4">
      <Input
        v-model="form.values.name"
        type="text"
        label="Name"
        :error="form.errors.name"
        autofocus
        autocomplete="name"
      />

      <Input
        v-model="form.values.email"
        type="email"
        label="Email"
        :error="form.errors.email"
        autocomplete="username"
      />

      <Input
        v-model="form.values.password"
        type="password"
        label="Password"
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

      <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Create account
      </Button>
    </form>

    <template #footer>
      Already have an account?
      <RouterLink :to="{ name: 'login' }" class="text-neutral-900 dark:text-white hover:underline ml-1">
        Log in
      </RouterLink>
    </template>
  </GuestLayout>
</template>
