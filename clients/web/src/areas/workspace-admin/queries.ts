import { computed } from 'vue'
import { useInfiniteQuery, useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

export const adminKeys = {
  settings: (workspace: string) => [...workspaceKey(workspace), 'admin-settings'] as const,
  diagnostics: (workspace: string) => [...workspaceKey(workspace), 'admin-diagnostics'] as const,
  disks: (workspace: string) => [...workspaceKey(workspace), 'storage-disks'] as const,
}

export function useWorkspaceSettings() {
  const { api } = useRuntime()
  const { id, isAdmin } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => adminKeys.settings(id.value ?? '')),
    enabled: computed(() => !!id.value && isAdmin.value),
    queryFn: async ({ queryKey: [, workspace], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/settings', { params: { path: { workspace } }, signal },
    )),
  })
}

export function useWorkspaceDiagnostics() {
  const { api } = useRuntime()
  const { id, isAdmin } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => adminKeys.diagnostics(id.value ?? '')),
    enabled: computed(() => !!id.value && isAdmin.value),
    queryFn: async ({ queryKey: [, workspace], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/settings/diagnostics', { params: { path: { workspace } }, signal },
    )),
  })
}

export function useStorageDisks() {
  const { api } = useRuntime()
  const { id, isAdmin } = useCurrentWorkspace()

  return useInfiniteQuery({
    queryKey: computed(() => adminKeys.disks(id.value ?? '')),
    enabled: computed(() => !!id.value && isAdmin.value),
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ queryKey: [, workspace], pageParam: cursor, signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/storage-disks',
      { params: { path: { workspace }, query: { cursor, limit: 50 } }, signal },
    )),
    getNextPageParam: page => page.meta.next_cursor ?? undefined,
  })
}
