<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { requireData } from '@/api/client'
import { useAuthActions } from '@/session/useAuthActions'

const { api } = useRuntime()

const { signedIn, setupCompleted } = useAuthActions()
const form = useApiForm({ name: '', email: '', password: '', password_confirmation: '', workspace_name: '' })

function submit() {
    return form.submit(async body => {
        const { me, workspace } = requireData(await api.POST('/setup', { body }))
        await setupCompleted()
        await signedIn(me, workspace.slug)
    })
}
</script>

<template>
  <GuestLayout>

    <!-- Full setup: account + workspace -->
      <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-1">
        Welcome to OpenCompany
      </h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400 mb-6">
        Create your admin account and workspace.
      </p>

      <form @submit.prevent="submit" class="space-y-4">
        <Input
          v-model="form.values.name"
          label="Your name"
          :error="form.errors.name"
          autofocus
          autocomplete="name"
        />

        <Input
          v-model="form.values.email"
          type="email"
          label="Email"
          :error="form.errors.email"
          autocomplete="email"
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

        <div class="border-t border-neutral-200 dark:border-neutral-700 my-2" />

        <Input
          v-model="form.values.workspace_name"
          label="Workspace name"
          :error="form.errors.workspace_name"
          placeholder="e.g., Acme Corp"
        />

        <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>
      <Button
          type="submit"
          full-width
          :loading="form.processing.value"
          :disabled="!form.values.name.trim() || !form.values.email.trim() || !form.values.password || !form.values.workspace_name.trim()"
        >
          Get started
        </Button>
      </form>

    <!-- Workspace only (already logged in, no workspace) -->
  </GuestLayout>
</template>
