import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { useInfiniteQuery, useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import type { paths } from '@/api/schema'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

export const workKeys = {
  tasks: (ws: string) => [...workspaceKey(ws), 'tasks'] as const,
  approvals: (ws: string) => [...workspaceKey(ws), 'approvals'] as const,
  activity: (ws: string) => [...workspaceKey(ws), 'activity'] as const,
  usage: (ws: string) => [...workspaceKey(ws), 'token-usage'] as const,
  status: (ws: string) => [...workspaceKey(ws), 'work-status'] as const,
  actors: (ws: string) => [...workspaceKey(ws), 'work-participants'] as const,
}

export type TaskFilters = NonNullable<paths['/workspaces/{workspace}/tasks']['get']['parameters']['query']>
export type ApprovalFilters = NonNullable<paths['/workspaces/{workspace}/approvals']['get']['parameters']['query']>
export type ActivityFilters = NonNullable<paths['/workspaces/{workspace}/activity']['get']['parameters']['query']>
export type UsagePeriod = NonNullable<NonNullable<paths['/workspaces/{workspace}/token-usage']['get']['parameters']['query']>['period']>

export function useTasks(filters: MaybeRefOrGetter<TaskFilters>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.tasks(id.value ?? ''), 'list', toValue(filters)] as const),
    enabled: computed(() => !!id.value),
    queryFn: async ({ queryKey: [, workspace, , , query], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/tasks', { params: { path: { workspace }, query }, signal },
    )),
  })
}

export function useTask(task: MaybeRefOrGetter<string>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.tasks(id.value ?? ''), 'detail', toValue(task)] as const),
    enabled: computed(() => !!id.value && !!toValue(task)),
    queryFn: async ({ queryKey: [, workspace, , , task], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/tasks/{task}', { params: { path: { workspace, task } }, signal },
    )),
  })
}

export function useSubtasks(task: MaybeRefOrGetter<string>, enabled: MaybeRefOrGetter<boolean>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useInfiniteQuery({
    queryKey: computed(() => [...workKeys.tasks(id.value ?? ''), 'subtasks', toValue(task)] as const),
    enabled: computed(() => !!id.value && toValue(enabled)),
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ queryKey: [, workspace, , , task], pageParam: cursor, signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/tasks/{task}/subtasks',
      { params: { path: { workspace, task }, query: { cursor, limit: 50 } }, signal },
    )),
    getNextPageParam: page => page.meta.next_cursor ?? undefined,
  })
}

export function useTaskCounts() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.tasks(id.value ?? ''), 'counts'] as const),
    enabled: computed(() => !!id.value),
    queryFn: async ({ queryKey: [, workspace], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/tasks/counts', { params: { path: { workspace } }, signal },
    )),
  })
}

export function useApprovals(filters: MaybeRefOrGetter<ApprovalFilters>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useInfiniteQuery({
    queryKey: computed(() => [...workKeys.approvals(id.value ?? ''), 'list', toValue(filters)] as const),
    enabled: computed(() => !!id.value),
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ queryKey: [, workspace, , , filters], pageParam: cursor, signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/approvals', { params: { path: { workspace }, query: { ...filters, cursor, limit: 50 } }, signal },
    )),
    getNextPageParam: page => page.meta.next_cursor ?? undefined,
  })
}

export function useApproval(approval: MaybeRefOrGetter<string>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.approvals(id.value ?? ''), 'detail', toValue(approval)] as const),
    enabled: computed(() => !!id.value && !!toValue(approval)),
    queryFn: async ({ queryKey: [, workspace, , , approval], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/approvals/{approval}', { params: { path: { workspace, approval } }, signal },
    )),
  })
}

export function useApprovalCounts() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.approvals(id.value ?? ''), 'counts'] as const),
    enabled: computed(() => !!id.value),
    queryFn: async ({ queryKey: [, workspace], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/approvals/counts', { params: { path: { workspace } }, signal },
    )),
  })
}

export function useActivity(filters: MaybeRefOrGetter<ActivityFilters>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useInfiniteQuery({
    queryKey: computed(() => [...workKeys.activity(id.value ?? ''), toValue(filters)] as const),
    enabled: computed(() => !!id.value),
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ queryKey: [, workspace, , filters], pageParam: cursor, signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/activity', { params: { path: { workspace }, query: { ...filters, cursor, limit: 50 } }, signal },
    )),
    getNextPageParam: page => page.meta.next_cursor ?? undefined,
  })
}

export function useWorkActors() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => workKeys.actors(id.value ?? '')),
    enabled: computed(() => !!id.value),
    queryFn: async ({ queryKey: [, workspace], signal }) => {
      let cursor: string | undefined
      const actors: import('./types').WorkActor[] = []
      do {
        const page = requireData(await api.GET('/workspaces/{workspace}/work-participants', {
          params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
        }))
        actors.push(...page.data)
        cursor = page.meta.next_cursor ?? undefined
      } while (cursor)
      return actors.sort((left, right) => left.name.localeCompare(right.name))
    },
  })
}

export function useTokenUsage(period: MaybeRefOrGetter<UsagePeriod>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...workKeys.usage(id.value ?? ''), toValue(period)] as const),
    enabled: computed(() => !!id.value),
    queryFn: async ({ queryKey: [, workspace, , period], signal }) => requireData(await api.GET(
      '/workspaces/{workspace}/token-usage', { params: { path: { workspace }, query: { period } }, signal },
    )),
  })
}
