import { useMutation } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { docsKeys } from './queries'
import type { DocumentInput, DocumentPatch, DocumentRecord } from './types'

export interface DocumentTarget {
  workspace: string
  document: string
}

export function useDocumentMutations() {
  const { api, queries } = useRuntime()
  const invalidateLists = (workspace: string) => queries.invalidateQueries({ queryKey: docsKeys.lists(workspace) })
  const cacheDocument = (record: DocumentRecord, workspace: string) => {
    queries.setQueryData(docsKeys.detail(workspace, record.id), record)
    void invalidateLists(workspace)
  }

  return {
    create: useMutation({
      mutationFn: async ({ workspace, body }: { workspace: string; body: DocumentInput }) => requireData(await api.POST(
        '/workspaces/{workspace}/documents', { params: { path: { workspace } }, body },
      )),
      onSuccess: (record, { workspace }) => cacheDocument(record, workspace),
    }),
    update: useMutation({
      mutationFn: async ({ workspace, document, body, baseVersion }: DocumentTarget & { body: DocumentPatch; baseVersion?: string }) => requireData(await api.PATCH(
        '/workspaces/{workspace}/documents/{document}', {
          params: { path: { workspace, document }, header: baseVersion ? { 'If-Match': '"' + baseVersion + '"' } : {} },
          body,
        },
      )),
      onMutate: ({ workspace, document }) => queries.cancelQueries({ queryKey: docsKeys.detail(workspace, document), exact: true }),
      onSuccess: (record, { workspace, document, body }) => {
        cacheDocument(record, workspace)
        if (body.save_version) void queries.invalidateQueries({ queryKey: docsKeys.versions(workspace, document) })
      },
    }),
    trash: useMutation({
      mutationFn: async (path: DocumentTarget) => {
        await api.DELETE('/workspaces/{workspace}/documents/{document}', { params: { path } })
      },
      onSuccess: (_, { workspace, document }) => {
        queries.removeQueries({ queryKey: docsKeys.detail(workspace, document) })
        return invalidateLists(workspace)
      },
    }),
    restoreVersion: useMutation({
      mutationFn: async ({ workspace, document, version, baseVersion }: DocumentTarget & { version: string; baseVersion: string }) => requireData(await api.POST(
        '/workspaces/{workspace}/documents/{document}/versions/{version}/restore', {
          params: { path: { workspace, document, version }, header: { 'If-Match': '"' + baseVersion + '"' } },
        },
      )),
      onMutate: ({ workspace, document }) => queries.cancelQueries({ queryKey: docsKeys.detail(workspace, document), exact: true }),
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
          params: { path: { workspace, document } }, body: { content, parent_id },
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
  const refresh = (_: unknown, { workspace, document }: DocumentTarget) =>
    queries.invalidateQueries({ queryKey: docsKeys.attachments(workspace, document) })

  return {
    upload: useMutation({
      mutationFn: async ({ workspace, document, file }: DocumentTarget & { file: File }) => {
        const multipart = new FormData()
        multipart.append('file', file)
        return requireData(await api.POST('/workspaces/{workspace}/documents/{document}/attachments', {
          params: { path: { workspace, document } },
          body: { file: file.name },
          bodySerializer: () => multipart,
        }))
      },
      onSuccess: refresh,
    }),
    remove: useMutation({
      mutationFn: async (path: DocumentTarget & { attachment: string }) => {
        await api.DELETE('/workspaces/{workspace}/documents/{document}/attachments/{attachment}', { params: { path } })
      },
      onSuccess: refresh,
    }),
  }
}
