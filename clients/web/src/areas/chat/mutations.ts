import { useMutation } from '@tanstack/vue-query'
import type { components } from '@/api/schema'
import { intentHeaders, requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { chatKeys } from './queries'

type Scope = { workspace: string; channel: string }
type Schemas = components['schemas']

function rememberChannel(
  queries: ReturnType<typeof useRuntime>['queries'],
  workspace: string,
  channel: Schemas['ChatChannel'],
) {
  queries.setQueryData<Schemas['ChatChannel'][]>(chatKeys.channels(workspace), rows => [
    channel, ...(rows ?? []).filter(row => row.id !== channel.id),
  ])
  void queries.invalidateQueries({ queryKey: chatKeys.channels(workspace) })
}

export function useCreateChatChannel() {
  const { api, queries } = useRuntime()
  return useMutation({
    mutationFn: async ({ workspace, body }: { workspace: string; body: Schemas['ChatChannelInput'] }) =>
      requireData(await api.POST('/workspaces/{workspace}/channels', { params: { path: { workspace }, header: intentHeaders() }, body })),
    onSuccess: (channel, { workspace }) => rememberChannel(queries, workspace, channel),
  })
}

export function useOpenChatDm() {
  const { api, queries } = useRuntime()
  return useMutation({
    mutationFn: async (path: { workspace: string; participant: string }) =>
      requireData(await api.PUT('/workspaces/{workspace}/direct-messages/{participant}', { params: { path } })),
    onSuccess: (channel, { workspace }) => rememberChannel(queries, workspace, channel),
  })
}

export function useChatMutations() {
  const { api, queries } = useRuntime()

  const postMessage = useMutation({
    mutationFn: async ({ path, body }: { path: Scope; body: Schemas['ChatMessageInput'] }) =>
      requireData(await api.POST('/workspaces/{workspace}/channels/{channel}/messages', { params: { path, header: intentHeaders() }, body })),
    onSuccess: (_, { path }) => {
      void queries.invalidateQueries({ queryKey: chatKeys.messages(path.workspace, path.channel) })
      void queries.invalidateQueries({ queryKey: chatKeys.channels(path.workspace) })
      void queries.invalidateQueries({ queryKey: chatKeys.tasks(path.workspace, path.channel) })
    },
  })

  async function upload(path: Scope, file: File) {
    const body = new FormData()
    body.set('file', file)
    return requireData(await api.POST('/workspaces/{workspace}/channels/{channel}/attachments', {
      params: { path, header: intentHeaders() },
      body: { file: file.name },
      bodySerializer: () => body,
    }))
  }

  return {
    postMessage: postMessage.mutateAsync,
    upload,
    markRead: (path: Scope) => api.PUT('/workspaces/{workspace}/channels/{channel}/read', { params: { path } }),
    setTyping: (path: Scope, is_typing: boolean) => api.PUT(
      '/workspaces/{workspace}/channels/{channel}/typing', { params: { path }, body: { is_typing } },
    ),
    stopResponse: async (path: Scope & { task: string }) => {
      await api.POST('/workspaces/{workspace}/channels/{channel}/response-tasks/{task}/cancel', { params: { path } })
      void queries.invalidateQueries({ queryKey: chatKeys.tasks(path.workspace, path.channel) })
    },
    compact: async (path: Scope) => requireData(await api.POST(
      '/workspaces/{workspace}/channels/{channel}/compact', { params: { path, header: intentHeaders() } },
    )),
  }
}
