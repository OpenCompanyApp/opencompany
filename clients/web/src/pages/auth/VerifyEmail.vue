<script setup lang="ts">
import GuestLayout from '@/pages/GuestLayout.vue'
import Button from '@/components/shared/Button.vue'
import { useRuntime } from '@/session/runtime'
import { useApiForm } from '@/api/useApiForm'

import { ref } from 'vue'
import { useAuthActions } from '@/session/useAuthActions'

const { api } = useRuntime()

const { signedOut } = useAuthActions()
const form = useApiForm({})
const verificationLinkSent = ref(false)

function submit() {
    return form.submit(async () => {
        await api.POST('/auth/email/verification-notification', { parseAs: 'text' })
        verificationLinkSent.value = true
    })
}
</script>

<template>
  <GuestLayout>

    <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-2">
      Verify your email
    </h1>

    <p class="text-sm text-neutral-600 dark:text-neutral-400 mb-6">
      Thanks for signing up! Before getting started, please verify your email
      address by clicking the link we just sent you.
    </p>

    <div
      v-if="verificationLinkSent"
      class="mb-4 text-sm font-medium text-green-600 dark:text-green-400"
    >
      A new verification link has been sent to your email address.
    </div>

    <form @submit.prevent="submit" class="space-y-4">
      <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

      <Button
        type="submit"
        full-width
        :loading="form.processing.value"
      >
        Resend verification email
      </Button>
    </form>

    <template #footer>
      <button
        type="button"
        @click="form.submit(signedOut)"
        class="text-neutral-900 dark:text-white hover:underline"
      >
        Log out
      </button>
    </template>
  </GuestLayout>
</template>
