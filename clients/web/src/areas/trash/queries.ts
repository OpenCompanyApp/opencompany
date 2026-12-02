import { computed, type Ref } from 'vue'
import { useInfiniteQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime } from '@/session/runtime'

export type TrashArea = components['schemas']['WorkPurgeScope']['area']
export type TrashEntry = components['schemas']['TrashEntry']

export const trashKey = (workspace: string | undefined) => ['workspace-trash', workspace] as const

export function useTrash(area: Ref<TrashArea>, open: Ref<boolean>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useInfiniteQuery({
    queryKey: computed(() => [...trashKey(id.value), area.value] as const),
    enabled: computed(() => open.value && !!id.value),
    initialPageParam: undefined as string | undefined,
    async queryFn({ queryKey: [, workspace, area], pageParam: cursor, signal }) {
      if (!workspace) throw new Error('No workspace selected.')
      const params = { path: { workspace }, query: { cursor } }
      switch (area) {
        case 'files': return requireData(await api.GET('/workspaces/{workspace}/files/trash', { params, signal }))
        case 'tables': return requireData(await api.GET('/workspaces/{workspace}/tables/trash', { params, signal }))
        case 'routines': return requireData(await api.GET('/workspaces/{workspace}/routines/trash', { params, signal }))
      }
    },
    getNextPageParam: page => page.meta.next_cursor ?? undefined,
  })
}
