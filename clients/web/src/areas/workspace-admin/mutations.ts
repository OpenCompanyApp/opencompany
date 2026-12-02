import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { filesCalendarKeys } from '@/areas/files-calendar/queries'
import { adminKeys } from './queries'
import type { CreateDisk, DiskPatch, SettingsCommand, SettingsPatch } from './types'

export function useUpdateWorkspaceSettings() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: async (body: SettingsPatch) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      const settings = requireData(await api.PATCH(
        '/workspaces/{workspace}/settings', { params: { path: { workspace } }, body },
      ))
      return { workspace, settings }
    },
    onSuccess: ({ workspace, settings }) => {
      queries.setQueryData(adminKeys.settings(workspace), settings)
    },
  })
}

export function useSettingsCommand() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: async (command: SettingsCommand) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      const result = requireData(await api.POST(
        '/workspaces/{workspace}/settings/commands/{command}', { params: { path: { workspace, command }, header: intentHeaders() } },
      ))
      return { workspace, result }
    },
    onSuccess: ({ workspace }) => {
      void queries.invalidateQueries({ queryKey: adminKeys.diagnostics(workspace) })
    },
  })
}

type DiskChange =
  | { kind: 'create'; key: string; body: CreateDisk }
  | { kind: 'edit'; disk: string; body: DiskPatch }
  | { kind: 'delete' | 'default' | 'test'; disk: string }

export function useDiskChange() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: async (change: DiskChange) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      if (change.kind === 'create') {
        await api.POST('/workspaces/{workspace}/storage-disks', {
          params: { path: { workspace }, header: { 'Idempotency-Key': change.key } },
          body: change.body,
        })
        return workspace
      }

      const path = { workspace, disk: change.disk }
      switch (change.kind) {
        case 'edit':
          await api.PATCH('/workspaces/{workspace}/storage-disks/{disk}', { params: { path }, body: change.body })
          break
        case 'delete':
          await api.DELETE('/workspaces/{workspace}/storage-disks/{disk}', { params: { path } })
          break
        case 'default':
          await api.POST('/workspaces/{workspace}/storage-disks/{disk}/make-default', { params: { path } })
          break
        case 'test':
          await api.POST('/workspaces/{workspace}/storage-disks/{disk}/test-connection', { params: { path } })
          break
      }
      return workspace
    },
    onSuccess: (workspace, change) => {
      if (change.kind !== 'test') return queries.invalidateQueries({ queryKey: filesCalendarKeys.disks(workspace) })
    },
  })
}
