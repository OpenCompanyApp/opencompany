import { usePendingTrash } from '@/areas/trash/usePendingTrash'
import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import { ApiError } from '@/api/errors'
import { useRuntime } from '@/session/runtime'
import { docsKeys } from './queries'
import type { DocumentAttachment, DocumentInput, DocumentPatch, DocumentRecord, DocumentSummary } from './types'

export interface DocumentTarget {
  workspace: string
  document: string
}

/** Drop the confirmed trash batch from all loaded tree and search snapshots. */
function documentSubtree(root: string, tree: DocumentSummary[]): Set<string> {
  const children = new Map<string, string[]>()
  for (const { id, parent_id } of tree) {
    if (!parent_id) continue
    const siblings = children.get(parent_id) ?? []
    siblings.push(id)
    children.set(parent_id, siblings)
  }

  const affected = new Set<string>()
  const pending = [root]
  while (pending.length) {
    const id = pending.pop()!
    if (affected.has(id)) continue
    affected.add(id)
    pending.push(...(children.get(id) ?? []))
  }
  return affected
}

export function useDocumentMutations() {
  const showPendingTrash = usePendingTrash()
  const { api, queries } = useRuntime()
  const invalidateLists = (workspace: string) => queries.invalidateQueries({ queryKey: docsKeys.lists(workspace) })
  const cacheDocument = (record: DocumentRecord, workspace: string) => {
    queries.setQueryData(docsKeys.detail(workspace, record.id), record)
    void invalidateLists(workspace)
  }

  const refreshAfterConflict = (error: unknown, { workspace, document }: DocumentTarget) => {
    if (error instanceof ApiError && [412, 428].includes(error.status)) {
      // A stale write returns only the current ETag. Read through the normal
      // authorized detail query and leave the draft on its original version.
      void queries.invalidateQueries({ queryKey: docsKeys.detail(workspace, document), exact: true })
    }
  }

  return {
    create: useMutation({
      mutationFn: async ({ workspace, body }: { workspace: string; body: DocumentInput }) => requireData(await api.POST(
        '/workspaces/{workspace}/documents', { params: { path: { workspace }, header: intentHeaders() }, body },
      )),
      onSuccess: (record, { workspace }) => cacheDocument(record, workspace),
    }),
    update: useMutation({
      mutationFn: async ({ workspace, document, body, baseVersion }: DocumentTarget & { body: DocumentPatch; baseVersion?: string }) => requireData(await api.PATCH(
        '/workspaces/{workspace}/documents/{document}', {
          params: { path: { workspace, document }, header: { ...(body.save_version ? intentHeaders() : {}), ...(baseVersion ? { 'If-Match': '"' + baseVersion + '"' } : {}) } },
          body,
        },
      )),
      onMutate: ({ workspace, document }) => queries.cancelQueries({ queryKey: docsKeys.detail(workspace, document), exact: true }),
      onError: refreshAfterConflict,
      onSuccess: (record, { workspace, document, body }) => {
        cacheDocument(record, workspace)
        if (body.save_version) void queries.invalidateQueries({ queryKey: docsKeys.versions(workspace, document) })
      },
    }),
    trash: useMutation({
      mutationFn: (path: DocumentTarget) =>
        api.DELETE('/workspaces/{workspace}/documents/{document}', { params: { path, header: intentHeaders() } }),
      onSuccess: ({ data }, { workspace, document }) => {
        if (data) {
          showPendingTrash(data, workspace)
          return
        }
        const tree = queries.getQueryData<DocumentSummary[]>(docsKeys.list(workspace)) ?? []
        const removed = documentSubtree(document, tree)
        queries.setQueriesData<DocumentSummary[]>({ queryKey: docsKeys.lists(workspace) }, existing =>
          existing?.filter(item => !removed.has(item.id)))
        for (const id of removed) queries.removeQueries({ queryKey: docsKeys.detail(workspace, id) })
        void invalidateLists(workspace)
      },
    }),
    restoreVersion: useMutation({
      mutationFn: async ({ workspace, document, version, baseVersion }: DocumentTarget & { version: string; baseVersion: string }) => requireData(await api.POST(
        '/workspaces/{workspace}/documents/{document}/versions/{version}/restore', {
          params: { path: { workspace, document, version }, header: { ...intentHeaders(), 'If-Match': '"' + baseVersion + '"' } },
        },
      )),
      onMutate: ({ workspace, document }) => queries.cancelQueries({ queryKey: docsKeys.detail(workspace, document), exact: true }),
      onError: refreshAfterConflict,
      onSuccess: (record, { workspace, document }) => {
        cacheDocument(record, workspace)
        void queries.invalidateQueries({ queryKey: docsKeys.versions(workspace, document) })
      },
    }),
  }
}

export function useCommentMutations() {
  const { api, queries } = useRuntime()
  const refresh = (_: unknown, { workspace, document }: DocumentTarget) =>
    queries.invalidateQueries({ queryKey: docsKeys.comments(workspace, document) })

  return {
    create: useMutation({
      mutationFn: async ({ workspace, document, content, parent_id }: DocumentTarget & { content: string; parent_id?: string }) => requireData(await api.POST(
        '/workspaces/{workspace}/documents/{document}/comments', {
          params: { path: { workspace, document }, header: intentHeaders() }, body: { content, parent_id },
        },
      )),
      onSuccess: refresh,
    }),
    resolve: useMutation({
      mutationFn: async ({ workspace, document, comment, resolved }: DocumentTarget & { comment: string; resolved: boolean }) => requireData(await api.PATCH(
        '/workspaces/{workspace}/documents/{document}/comments/{comment}', {
          params: { path: { workspace, document, comment } }, body: { resolved },
        },
      )),
      onSuccess: refresh,
    }),
    remove: useMutation({
      mutationFn: async (path: DocumentTarget & { comment: string }) => {
        await api.DELETE('/workspaces/{workspace}/documents/{document}/comments/{comment}', { params: { path } })
      },
      onSuccess: refresh,
    }),
  }
}

export function useAttachmentMutations() {
  const { api, queries } = useRuntime()
  const refresh = ({ workspace, document }: DocumentTarget) =>
    queries.invalidateQueries({ queryKey: docsKeys.attachments(workspace, document) })

  return {
    upload: useMutation({
      mutationFn: async ({ workspace, document, file }: DocumentTarget & { file: File }) => {
        const multipart = new FormData()
        multipart.append('file', file)
        return requireData(await api.POST('/workspaces/{workspace}/documents/{document}/attachments', {
          params: { path: { workspace, document }, header: intentHeaders() },
          body: { file: file.name },
          bodySerializer: () => multipart,
        }))
      },
      onSuccess: (attachment, target) => {
        const key = docsKeys.attachments(target.workspace, target.document)
        queries.setQueryData<DocumentAttachment[]>(key, existing => [...(existing ?? []).filter(item => item.id !== attachment.id), attachment])
        void refresh(target)
      },
    }),
    remove: useMutation({
      mutationFn: async (path: DocumentTarget & { attachment: string }) => {
        await api.DELETE('/workspaces/{workspace}/documents/{document}/attachments/{attachment}', { params: { path } })
      },
      onSuccess: (_, target) => {
        const key = docsKeys.attachments(target.workspace, target.document)
        queries.setQueryData<DocumentAttachment[]>(key, existing => existing?.filter(item => item.id !== target.attachment))
        void refresh(target)
      },
    }),
  }
}
