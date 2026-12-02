import { useQuery } from '@tanstack/vue-query'
import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { workspaceKey } from '@/session/queries'

type Scope = MaybeRefOrGetter<string | undefined>

export const docsKeys = {
  root: (workspace: string) => [...workspaceKey(workspace), 'documents'] as const,
  lists: (workspace: string) => [...docsKeys.root(workspace), 'lists'] as const,
  list: (workspace: string) => [...docsKeys.lists(workspace), 'tree'] as const,
  search: (workspace: string, query: string) => [...docsKeys.lists(workspace), 'search', query] as const,
  detail: (workspace: string, document: string) => [...docsKeys.root(workspace), 'detail', document] as const,
  comments: (workspace: string, document: string) => [...docsKeys.detail(workspace, document), 'comments'] as const,
  versions: (workspace: string, document: string) => [...docsKeys.detail(workspace, document), 'versions'] as const,
  attachments: (workspace: string, document: string) => [...docsKeys.detail(workspace, document), 'attachments'] as const,
}

/** The tree and threaded comments need the entire relationship set. Reuse the server's opaque cursor. */
export async function collectPages<T>(load: (cursor?: string) => Promise<{ data: T[]; meta: { next_cursor: string | null } }>): Promise<T[]> {
  const items: T[] = []
  let cursor: string | undefined
  do {
    const page = await load(cursor)
    items.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
  } while (cursor)
  return items
}

export function useDocuments(workspace: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const id = toValue(workspace) ?? ''
    return {
      queryKey: docsKeys.list(id),
      enabled: !!id,
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/documents', {
          params: { path: { workspace: id }, query: { cursor, limit: 100 } },
          signal,
        },
      ))),
    }
  }))
}

export function useDocumentSearch(workspace: Scope, search: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const id = toValue(workspace) ?? ''
    const query = toValue(search)?.trim() ?? ''
    return {
      queryKey: docsKeys.search(id, query),
      enabled: !!id && query.length >= 2,
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/documents/search', {
          params: { path: { workspace: id }, query: { query, cursor, limit: 100 } },
          signal,
        },
      ))),
    }
  }))
}

export function useDocument(workspace: Scope, document: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: toValue(workspace) ?? '', document: toValue(document) ?? '' }
    return {
      queryKey: docsKeys.detail(path.workspace, path.document),
      enabled: !!path.workspace && !!path.document,
      queryFn: async ({ signal }: { signal: AbortSignal }) => requireData(await api.GET('/workspaces/{workspace}/documents/{document}', {
        params: { path }, signal,
      })),
    }
  }))
}

export function useDocumentComments(workspace: Scope, document: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: toValue(workspace) ?? '', document: toValue(document) ?? '' }
    return {
      queryKey: docsKeys.comments(path.workspace, path.document),
      enabled: !!path.workspace && !!path.document,
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/documents/{document}/comments', {
          params: { path, query: { cursor, limit: 100 } }, signal,
        },
      ))),
    }
  }))
}

export function useDocumentVersions(workspace: Scope, document: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: toValue(workspace) ?? '', document: toValue(document) ?? '' }
    return {
      queryKey: docsKeys.versions(path.workspace, path.document),
      enabled: !!path.workspace && !!path.document,
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/documents/{document}/versions', {
          params: { path, query: { cursor, limit: 100 } }, signal,
        },
      ))),
    }
  }))
}

export function useDocumentAttachments(workspace: Scope, document: Scope) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: toValue(workspace) ?? '', document: toValue(document) ?? '' }
    return {
      queryKey: docsKeys.attachments(path.workspace, path.document),
      enabled: !!path.workspace && !!path.document,
      queryFn: ({ signal }: { signal: AbortSignal }) => collectPages(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/documents/{document}/attachments', {
          params: { path, query: { cursor, limit: 100 } }, signal,
        },
      ))),
    }
  }))
}
