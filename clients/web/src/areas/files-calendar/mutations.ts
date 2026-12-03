import { usePendingTrash } from '@/areas/trash/usePendingTrash'
import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime } from '@/session/runtime'
import type { components } from '@/api/schema'
import { filesCalendarKeys, type EventWindow } from './queries'
import { downloadBlob } from './download'

type Schemas = components['schemas']

function multipart(body: Record<string, string | Blob | undefined>) {
  const form = new FormData()
  for (const [key, value] of Object.entries(body)) {
    if (value !== undefined) form.append(key, value)
  }
  return form
}

function useAreaMutations() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()

  // Capture the input workspace once per intent. A late mutation response may
  // finish after the route has moved to another workspace.
  function mutation<Input, Result>(
    key: (ws: string) => readonly unknown[],
    send: (workspace: string, input: Input) => Promise<Result>,
    extraKey?: (ws: string) => readonly unknown[],
  ) {
    return useMutation({
      mutationFn: async (input: Input) => {
        const workspace = id.value
        if (!workspace) throw new Error('No workspace selected.')
        const result = await send(workspace, input)
        await Promise.all([
          queries.invalidateQueries({ queryKey: key(workspace) }),
          extraKey ? queries.invalidateQueries({ queryKey: extraKey(workspace) }) : undefined,
        ])
        return result
      },
    })
  }
  return { api, id, mutation }
}

export function useFileMutations() {
  const { api, mutation } = useAreaMutations()
  const key = filesCalendarKeys.files
  const showPendingTrash = usePendingTrash()
  return {
    createFolder: mutation(key, (workspace, body: Schemas['CreateFolderInput']) => api.POST('/workspaces/{workspace}/folders', {
      params: { path: { workspace }, header: intentHeaders() }, body,
    }), filesCalendarKeys.disks),
    uploadFile: mutation(key, (workspace, body: { file: File; folder_id?: string; disk_id?: string }) => api.POST('/workspaces/{workspace}/files', {
      params: { path: { workspace }, header: intentHeaders() },
      body: { ...body, file: body.file.name },
      bodySerializer: () => multipart(body),
    }), filesCalendarKeys.disks),
    renameFile: mutation(key, (workspace, { file, name }: { file: string; name: string }) => api.PATCH('/workspaces/{workspace}/files/{file}', {
      params: { path: { workspace, file } }, body: { name },
    })),
    deleteFile: mutation(key, async (workspace, file: string) => {
      const result = await api.DELETE('/workspaces/{workspace}/files/{file}', {
        params: { path: { workspace, file }, header: intentHeaders() },
      })
      if (result.data) showPendingTrash(result.data, workspace)
      return result
    }),
  }
}

export function useCalendarMutations() {
  const { api, id, mutation } = useAreaMutations()
  const key = filesCalendarKeys.events
  const feedKey = filesCalendarKeys.feeds
  return {
    createEvent: mutation(key, (workspace, body: Schemas['CreateCalendarEventInput']) => api.POST('/workspaces/{workspace}/calendar/events', {
      params: { path: { workspace }, header: intentHeaders() }, body,
    })),
    updateEvent: mutation(key, (workspace, { event, body }: { event: string; body: Schemas['UpdateCalendarEventInput'] }) =>
      api.PATCH('/workspaces/{workspace}/calendar/events/{event}', { params: { path: { workspace, event } }, body })),
    deleteEvent: mutation(key, (workspace, event: string) => api.DELETE('/workspaces/{workspace}/calendar/events/{event}', {
      params: { path: { workspace, event } },
    })),
    importFile: mutation(key, (workspace, file: File) => api.POST('/workspaces/{workspace}/calendar/import-file', {
      params: { path: { workspace }, header: intentHeaders() }, body: { file: file.name }, bodySerializer: () => multipart({ file }),
    })),
    importUrl: mutation(key, async (workspace, url: string) => requireData(await api.POST('/workspaces/{workspace}/calendar/import-url', {
      params: { path: { workspace }, header: intentHeaders() }, body: { url },
    }))),
    createFeed: mutation(feedKey, (workspace, name: string) => api.POST('/workspaces/{workspace}/calendar/feeds', {
      params: { path: { workspace }, header: intentHeaders() }, body: { name },
    })),
    deleteFeed: mutation(feedKey, (workspace, feed: string) => api.DELETE('/workspaces/{workspace}/calendar/feeds/{feed}', {
      params: { path: { workspace, feed } },
    })),
    async exportEvents(query: EventWindow) {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      const blob = requireData(await api.GET('/workspaces/{workspace}/calendar/export', {
        params: { path: { workspace }, query }, parseAs: 'blob',
      }))
      downloadBlob(blob, 'calendar.ics')
    },
  }
}
