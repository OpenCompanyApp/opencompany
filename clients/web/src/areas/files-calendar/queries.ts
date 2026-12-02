import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import type { paths } from '@/api/schema'
import { workspaceKey } from '@/session/queries'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime } from '@/session/runtime'

export const filesCalendarKeys = {
  files: (ws: string) => [...workspaceKey(ws), 'files'] as const,
  disks: (ws: string) => [...workspaceKey(ws), 'storage-disks'] as const,
  events: (ws: string) => [...workspaceKey(ws), 'calendar-events'] as const,
  feeds: (ws: string) => [...workspaceKey(ws), 'calendar-feeds'] as const,
}

type FileFilters = Omit<NonNullable<paths['/workspaces/{workspace}/files']['get']['parameters']['query']>, 'cursor' | 'limit'>
export type EventWindow = { starts_at: string; ends_at: string }

/**
 * These views arrange an entire directory or visible calendar window. Follow
 * the cursor under one cancellable query so sorting and calendar layout never
 * operate on a partial snapshot.
 */
export async function collectPages<T>(load: (cursor?: string) => Promise<{ data: T[]; meta: { next_cursor: string | null } }>) {
  const items: T[] = []
  let cursor: string | undefined
  do {
    const page = await load(cursor)
    items.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
  } while (cursor)
  return items
}

export function useFiles(filters: MaybeRefOrGetter<FileFilters>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => [...filesCalendarKeys.files(id.value ?? ''), toValue(filters)] as const),
    enabled: computed(() => !!id.value),
    queryFn: ({ queryKey: [, workspace, , filters], signal }) =>
      collectPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/files', {
        params: { path: { workspace }, query: { ...filters, cursor, limit: 100 } }, signal,
      }))),
  })
}

export function useDisks() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => filesCalendarKeys.disks(id.value ?? '')),
    enabled: computed(() => !!id.value),
    queryFn: ({ queryKey: [, workspace], signal }) =>
      collectPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/storage-disks', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      }))),
  })
}

export function useCalendarEvents(window: MaybeRefOrGetter<EventWindow>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => [...filesCalendarKeys.events(id.value ?? ''), toValue(window)] as const),
    enabled: computed(() => !!id.value),
    queryFn: ({ queryKey: [, workspace, , window], signal }) =>
      collectPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/calendar/events', {
        params: { path: { workspace }, query: { ...window, cursor, limit: 100 } }, signal,
      }))),
  })
}

export function useCalendarFeeds() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()

  return useQuery({
    queryKey: computed(() => filesCalendarKeys.feeds(id.value ?? '')),
    enabled: computed(() => !!id.value),
    queryFn: ({ queryKey: [, workspace], signal }) =>
      collectPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/calendar/feeds', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      }))),
  })
}

/** Recurrence clicks edit the stored series, which has its original start time. */
export function useCalendarEvent(series: MaybeRefOrGetter<string | undefined>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery({
    queryKey: computed(() => [...filesCalendarKeys.events(id.value ?? ''), 'detail', toValue(series) ?? ''] as const),
    enabled: computed(() => !!id.value && !!toValue(series)),
    queryFn: async ({ queryKey: [, workspace, , , event], signal }) =>
      requireData(await api.GET('/workspaces/{workspace}/calendar/events/{event}', {
        params: { path: { workspace, event } }, signal,
      })),
  })
}
