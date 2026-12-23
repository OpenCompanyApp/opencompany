<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import GuestLayout from '@/pages/GuestLayout.vue'
import Input from '@/components/shared/Input.vue'
import Button from '@/components/shared/Button.vue'
import { requireData } from '@/api/client'
import { ApiError } from '@/api/errors'
import { useApiForm } from '@/api/useApiForm'
import { useRuntime, useSession } from '@/session/runtime'
import type { components } from '@/api/schema'

type Schemas = components['schemas']

const accessLabels: Record<Schemas['DeviceScope'], string> = {
    'me.read': 'See your name, email address and role',
    'workspace.read': 'Read everything you can see in the workspace',
    'workspace.write': 'Make changes in the workspace as you',
    'audit.read': 'Read the audit log',
}

const { api } = useRuntime()
const route = useRoute()
const { data: session } = useSession()
const memberships = computed(() => session.value?.memberships ?? [])

const form = useApiForm({ user_code: '' })
const workspace = ref('')
const device = ref<Schemas['PendingDeviceSignIn'] | null>(null)
const answered = ref<'approve' | 'deny' | null>(null)

// A link carries the code after "#". It only fills in the field: the person
// still compares the code with their device and chooses an answer.
watch(() => route.hash, hash => {
    form.values.user_code = formatCode(hash)
    device.value = null
    answered.value = null
}, { immediate: true })

watch(memberships, ([first]) => { workspace.value ||= first?.workspace.id ?? '' }, { immediate: true })

function formatCode(value: string) {
    const letters = value.toUpperCase().replace(/[^A-Z]/g, '').slice(0, 8)
    return letters.length > 4 ? `${letters.slice(0, 4)}-${letters.slice(4)}` : letters
}

/** The server gives unknown, used and expired codes the same 404. */
function withCode(action: (body: { user_code: string }) => Promise<void>) {
    return form.submit(async body => {
        try {
            await action(body)
        } catch (error) {
            if (!(error instanceof ApiError) || error.status !== 404) throw error
            device.value = null
            throw new ApiError('This code is not valid or has expired. Check it, or start again on the device.', error.code, error.status)
        }
    })
}

function lookUp() {
    return withCode(async body => {
        device.value = requireData(await api.POST('/auth/device-sign-ins/lookup', { body }))
    })
}

function answer(choice: 'approve' | 'deny') {
    return withCode(async body => {
        await api.POST(`/workspaces/{workspace}/device-sign-ins/${choice}`, {
            params: { path: { workspace: workspace.value } }, body,
        })
        answered.value = choice
    })
}
</script>

<template>
  <GuestLayout>
    <div v-if="device && answered" role="status">
      <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-2">
        {{ answered === 'approve' ? 'Device approved' : 'Device refused' }}
      </h1>
      <p class="text-sm text-neutral-600 dark:text-neutral-400 break-words">
        <template v-if="answered === 'approve'">Go back to <bdi>{{ device.device_name }}</bdi>. It signs in by itself in a few seconds.</template>
        <template v-else><bdi>{{ device.device_name }}</bdi> did not get access.</template>
      </p>
    </div>

    <div v-else-if="device" class="space-y-4 text-sm text-neutral-600 dark:text-neutral-400">
      <h1 class="text-xl font-semibold text-neutral-900 dark:text-white">
        Allow this device?
      </h1>

      <p class="break-words">
        <bdi class="font-medium text-neutral-900 dark:text-white">{{ device.device_name }}</bdi>
        wants to sign in as {{ session?.user.name }}.
      </p>

      <template v-if="memberships.length">
        <fieldset v-if="memberships.length > 1">
          <legend class="mb-1.5 font-medium text-neutral-700 dark:text-neutral-200">Workspace</legend>
          <div class="max-h-40 space-y-2 overflow-y-auto">
            <label v-for="{ workspace: item } in memberships" :key="item.id" class="flex items-center gap-2 cursor-pointer">
              <input v-model="workspace" type="radio" name="workspace" :value="item.id" class="shrink-0 accent-neutral-900 dark:accent-white dark:[color-scheme:dark]" />
              <span class="min-w-0 break-words">{{ item.name }}</span>
            </label>
          </div>
        </fieldset>
        <p v-else>
          Workspace: <span class="font-medium text-neutral-900 dark:text-white">{{ memberships[0]?.workspace.name }}</span>
        </p>

        <div>
          <h2 class="mb-1.5 font-medium text-neutral-700 dark:text-neutral-200">It will be able to</h2>
          <ul class="list-disc space-y-1 pl-5">
            <li v-for="scope in device.scopes" :key="scope">{{ accessLabels[scope] }}</li>
          </ul>
        </div>

        <p class="border-t border-neutral-200 dark:border-neutral-800 pt-4">
          Approve only if you started this yourself and the device shows
          <span class="whitespace-nowrap font-mono text-neutral-900 dark:text-white">{{ formatCode(form.values.user_code) }}</span>.
        </p>

        <p v-if="form.message.value" role="alert" class="text-red-600 dark:text-red-400">{{ form.message.value }}</p>

        <div class="flex gap-3">
          <Button variant="secondary" full-width :disabled="form.processing.value" @click="answer('deny')">
            Deny
          </Button>
          <Button full-width :disabled="form.processing.value" @click="answer('approve')">
            Approve
          </Button>
        </div>
      </template>

      <p v-else>
        A device signs in to a workspace, and you are not in one yet.
        <RouterLink :to="{ name: 'create-workspace' }" class="text-neutral-900 dark:text-white underline">Create a workspace</RouterLink>
      </p>
    </div>

    <template v-else>
      <h1 class="text-xl font-semibold text-neutral-900 dark:text-white mb-2">
        Sign in a device
      </h1>

      <p class="text-sm text-neutral-600 dark:text-neutral-400 mb-6">
        Enter the code that the app on your device shows.
      </p>

      <form @submit.prevent="lookUp" class="space-y-4">
        <Input
          v-model="form.values.user_code"
          label="Code"
          placeholder="XXXX-XXXX"
          :error="form.errors.user_code"
          autofocus
        />

        <p v-if="form.message.value" role="alert" class="text-sm text-red-600 dark:text-red-400">{{ form.message.value }}</p>

        <Button
          type="submit"
          full-width
          :loading="form.processing.value"
        >
          Continue
        </Button>
      </form>
    </template>
  </GuestLayout>
</template>
