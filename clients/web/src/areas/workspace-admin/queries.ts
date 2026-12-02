import { nextPageCursor } from '@/api/pagination'
import { computed, type Ref } from 'vue'
import { useInfiniteQuery, useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import { filesCalendarKeys } from '@/areas/files-calendar/queries'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

export const adminKeys = {
  settings: (workspace: string) => [...workspaceKey(workspace), 'admin-settings'] as const,
  diagnostics: (workspace: string) => [...workspaceKey(workspace), 'admin-diagnostics'] as const,
  // The Files picker uses a flat data array at the base key. Settings adds
  // a suffix for its paginated representation and its admin-only details.
  disks: (workspace: string) => [...filesCalendarKeys.disks(workspace), 'settings'] as const,
  diskConfiguration: (workspace: string, disk: string) => [...filesCalendarKeys.disks(workspace), 'configuration', disk] as const,
}

export function useWorkspaceSettings() {
  const { api } = useRuntime()
  const { id, isAdmin } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => adminKeys.settings(id.value ?? '')),
    enabled: computed(() => !!id.value && isAdmin.value),
    // Surface authorization and transport failures immediately. The page has an explicit retry.
    retry: false,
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
    getNextPageParam: nextPageCursor,
  })
}

export function useStorageDiskConfiguration(disk: Ref<string>, open: Ref<boolean>) {
  const { api } = useRuntime()
  const { id, isAdmin } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => adminKeys.diskConfiguration(id.value ?? '', disk.value)),
    enabled: computed(() => !!id.value && isAdmin.value && !!disk.value && open.value),
    queryFn: async ({ queryKey: [, workspace, , , disk], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/storage-disks/{disk}/configuration', { params: { path: { workspace, disk } }, signal },
    )),
  })
}
