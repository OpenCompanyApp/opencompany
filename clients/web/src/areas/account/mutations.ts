import { useMutation } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { sessionKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'

type Me = components['schemas']['Me']

/** Profile writes update the shell's session snapshot while preserving workspace memberships. */
export function useAccountMutations() {
  const { api, queries, clearSession } = useRuntime()
  const updateProfile = useMutation({
    mutationFn: async (body: { name: string; email: string }) => requireData(await api.PATCH('/me', { body })),
    onSuccess: async user => {
      await queries.cancelQueries({ queryKey: sessionKey })
      queries.setQueryData<Me | null>(sessionKey, session => session ? { ...session, user } : session)
    },
  })

  const changePassword = useMutation({
    gcTime: 0,
    mutationFn: async (body: { current_password: string; password: string; password_confirmation: string }) => {
      await api.PUT('/me/password', { body })
    },
  })

  const sendVerification = useMutation({
    mutationFn: async () => { await api.POST('/auth/email/verification-notification', { parseAs: 'text' }) },
  })

  const removeAccount = useMutation({
    gcTime: 0,
    mutationFn: async (body: { password: string }) => { await api.DELETE('/me', { body }) },
    onSuccess: clearSession,
  })

  return { updateProfile, changePassword, sendVerification, removeAccount }
}
