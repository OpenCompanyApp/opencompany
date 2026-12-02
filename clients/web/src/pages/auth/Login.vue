<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import Checkbox from '@/components/shared/Checkbox.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { useClientConfig } from '@/session/runtime'
import { useAuthActions } from '@/session/useAuthActions'
import { requireData } from '@/api/client'
import { useRoute } from 'vue-router'

const { api } = useRuntime()

const route = useRoute()
const { data: config } = useClientConfig()
const { signedIn } = useAuthActions()
const form = useApiForm({ email: '', password: '', remember: false })

async function submit() {
    await form.submit(async body => {
        await signedIn(requireData(await api.POST('/auth/login', { body })))
    })
    form.reset('password')
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-6">
      Welcome back
    </h1>

    <div v-if="route.query.reset === '1'" class="mb-4 text-sm font-medium text-green-600 dark:text-green-400">
      Your password was reset.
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

      <Input
        v-model="form.values.password"
        type="password"
        label="Password"
        :error="form.errors.password"
        autocomplete="current-password"
      />

      <div class="flex items-center justify-between">
        <label class="flex items-center gap-2 cursor-pointer">
          <Checkbox v-model:checked="form.values.remember" />
          <span class="text-sm text-neutral-600 dark:text-neutral-400">Remember me</span>
        </label>

        <RouterLink
          v-if="config?.auth.password_reset_enabled"
           :to="{ name: 'forgot-password' }"
          class="text-sm text-neutral-500 hover:text-neutral-900 dark:hover:text-white transition-colors"
        >
          Forgot password?
        </RouterLink>
      </div>

      <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Log in
      </Button>
    </form>

    <template v-if="config?.auth.registration_open" #footer>
      <RouterLink :to="{ name: 'register' }" class="text-neutral-900 dark:text-white hover:underline">Create account</RouterLink>
    </template>
  </GuestLayout>
</template>
