import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import type { Schema } from './types'

export const tableKey = (workspace: string, ...segments: string[]) => ['workspace', workspace, 'tables', ...segments]
export const listKey = (workspace: string, ...segments: string[]) => ['workspace', workspace, 'lists', ...segments]

interface CursorPage<T> {
  data: T[]
  meta: Schema['CursorMeta']
}

/** Tree and schema views need the complete collection, even when it spans several HTTP pages. */
export async function collectPages<T>(load: (cursor?: string) => Promise<CursorPage<T>>): Promise<T[]> {
  const entries: T[] = []
  let cursor: string | undefined
  do {
    const page = await load(cursor)
    entries.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
  } while (cursor)
  return entries
}

export function useTableCatalog() {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  const tables = useQuery(computed(() => {
    const workspace = id.value ?? ''
    return {
      enabled: !!workspace,
      queryKey: tableKey(workspace, 'catalog'),
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/tables', { params: { path: { workspace }, query: { cursor, limit: 100 } }, signal },
      ))),
    }
  }))
  const stats = useQuery(computed(() => {
    const workspace = id.value ?? ''
    return {
      enabled: !!workspace,
      queryKey: tableKey(workspace, 'stats'),
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/tables/stats', { params: { path: { workspace }, query: { cursor, limit: 100 } }, signal },
      ))),
    }
  }))
  return { tables, stats }
}

export function useTableSchema(tableId: MaybeRefOrGetter<string>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  const path = computed(() => ({ workspace: id.value ?? '', table: toValue(tableId) }))

  const table = useQuery(computed(() => {
    const params = path.value
    return {
      enabled: !!params.workspace && !!params.table,
      queryKey: tableKey(params.workspace, params.table),
      queryFn: async ({ signal }: { signal: AbortSignal }) => requireData(await api.GET(
        '/workspaces/{workspace}/tables/{table}', { params: { path: params }, signal },
      )),
    }
  }))
  const columns = useQuery(computed(() => {
    const params = path.value
    return {
      enabled: !!params.workspace && !!params.table,
      queryKey: tableKey(params.workspace, params.table, 'columns'),
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/tables/{table}/columns', { params: { path: params, query: { cursor, limit: 100 } }, signal },
      ))),
    }
  }))
  const views = useQuery(computed(() => {
    const params = path.value
    return {
      enabled: !!params.workspace && !!params.table,
      queryKey: tableKey(params.workspace, params.table, 'views'),
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/tables/{table}/views', { params: { path: params, query: { cursor, limit: 100 } }, signal },
      ))),
    }
  }))
  return { table, columns, views }
}

/** Use one server page for the grid. The selection and its bulk mutations are page-scoped. */
export function useTableRows(tableId: MaybeRefOrGetter<string>, filters: MaybeRefOrGetter<{
  cursor?: string
  search?: string
  state: 'live' | 'trashed'
  all: boolean
}>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useQuery(computed(() => {
    const workspace = id.value ?? ''
    const table = toValue(tableId)
    const { cursor, search, state, all } = toValue(filters)
    return {
      enabled: !!workspace && !!table,
      queryKey: tableKey(workspace, table, 'rows', state, search ?? '', all ? 'all' : cursor ?? ''),
      queryFn: async ({ signal }: { signal: AbortSignal }): Promise<CursorPage<Schema['TableRow']>> => {
        const load = async (after?: string) => requireData(await api.GET(
          '/workspaces/{workspace}/tables/{table}/rows', {
            params: { path: { workspace, table }, query: { cursor: after, search, state, limit: all ? 100 : 50 } },
            signal,
          },
        ))
        if (!all) return load(cursor)

        // Calendar, kanban and gallery group across the whole filtered table.
        return { data: await collectPages(load), meta: { next_cursor: null, prev_cursor: null, has_more: false } }
      },
    }
  }))
}

export function useLists(itemId: MaybeRefOrGetter<string | null>) {
  const { api } = useRuntime()
  const { id } = useCurrentWorkspace()

  function directory<T>(key: string, load: (workspace: string, query: { cursor?: string; limit: number }, signal: AbortSignal) => Promise<CursorPage<T>>) {
    return useQuery(computed(() => {
      const workspace = id.value ?? ''
      return {
        enabled: !!workspace,
        queryKey: listKey(workspace, key),
        queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(cursor => load(workspace, { cursor, limit: 100 }, signal)),
      }
    }))
  }

  return {
    items: directory('items', async (workspace, query, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/list-items', { params: { path: { workspace }, query }, signal },
    ))),
    statuses: directory('statuses', async (workspace, query, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/list-statuses', { params: { path: { workspace }, query }, signal },
    ))),
    assignees: directory('assignees', async (workspace, query, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/list-assignees', { params: { path: { workspace }, query }, signal },
    ))),
    channels: directory('channels', async (workspace, query, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/list-channels', { params: { path: { workspace }, query }, signal },
    ))),
    comments: useQuery(computed(() => {
      const workspace = id.value ?? ''
      const item = toValue(itemId) ?? ''
      return {
        enabled: !!workspace && !!item,
        queryKey: listKey(workspace, 'comments', item),
        queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
          '/workspaces/{workspace}/list-items/{item}/comments', {
            params: { path: { workspace, item }, query: { cursor, limit: 100 } }, signal,
          },
        ))),
      }
    })),
  }
}
