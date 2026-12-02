import { workKeys } from '@/areas/work/queries'
import { computed, type Ref } from 'vue'
import { infiniteQueryOptions, queryOptions, useInfiniteQuery, useQuery } from '@tanstack/vue-query'
import type { components } from '@/api/schema'
import { requireData, type createApiClient } from '@/api/client'
import { useRuntime } from '@/session/runtime'

type Api = ReturnType<typeof createApiClient>
type Page<T> = { data: T[]; meta: { next_cursor: string | null } }

/** Pickers and the rail search over the complete readable set. History pages on demand. */
async function listAll<T>(read: (cursor?: string) => Promise<Page<T>>): Promise<T[]> {
  const values: T[] = []
  let cursor: string | undefined
  do {
    const page = await read(cursor)
    values.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
  } while (cursor)
  return values
}

export const chatKeys = {
  channels: (workspace?: string) => ['workspace', workspace, 'chat-channels'] as const,
  participants: (workspace?: string) => ['workspace', workspace, 'chat-participants'] as const,
  messages: (workspace?: string, channel?: string) => ['workspace', workspace, 'chat-messages', channel] as const,
  tasks: (workspace?: string, channel?: string) => ['workspace', workspace, 'chat-response-tasks', channel] as const,
  approvals: (workspace?: string, channel?: string) => [...workKeys.approvals(workspace ?? ''), 'chat-cards', channel] as const,
  status: (workspace?: string, channel?: string) => ['workspace', workspace, 'chat-status', channel] as const,
}

export const channelsQuery = (api: Api, workspace?: string) => queryOptions({
  queryKey: chatKeys.channels(workspace),
  enabled: !!workspace,
  queryFn: ({ signal }) => listAll<components['schemas']['ChatChannel']>(async cursor => requireData(await api.GET(
    '/workspaces/{workspace}/channels',
    { params: { path: { workspace: workspace! }, query: { cursor, limit: 100 } }, signal },
  ))),
})

export const participantsQuery = (api: Api, workspace?: string) => queryOptions({
  queryKey: chatKeys.participants(workspace),
  enabled: !!workspace,
  queryFn: ({ signal }) => listAll<components['schemas']['ChatParticipant']>(async cursor => requireData(await api.GET(
    '/workspaces/{workspace}/chat-participants',
    { params: { path: { workspace: workspace! }, query: { cursor, limit: 100 } }, signal },
  ))),
})

export function useChatParticipants(workspace: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useQuery(computed(() => participantsQuery(api, workspace.value)))
}

export function useChatChannels(workspace: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useQuery(computed(() => channelsQuery(api, workspace.value)))
}

export function useChatHistory(workspace: Ref<string | undefined>, channel: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useInfiniteQuery(computed(() => {
    const path = { workspace: workspace.value!, channel: channel.value! }
    return infiniteQueryOptions({
      queryKey: chatKeys.messages(path.workspace, path.channel),
      enabled: !!path.workspace && !!path.channel,
      initialPageParam: undefined as string | undefined,
      getNextPageParam: (page: components['schemas']['ChatMessagePage']) => page.meta.next_cursor ?? undefined,
      queryFn: async ({ pageParam, signal }) => requireData(await api.GET(
        '/workspaces/{workspace}/channels/{channel}/messages',
        { params: { path, query: { cursor: pageParam, limit: 50 } }, signal },
      )),
    })
  }))
}

/** Resolve a message within its channel before trying to locate it in history. */
export function useChatMessage(workspace: Ref<string | undefined>, channel: Ref<string | undefined>, message: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: workspace.value!, channel: channel.value!, message: message.value! }
    return queryOptions({
      queryKey: ['workspace', path.workspace, 'chat-message', path.channel, path.message],
      enabled: !!path.workspace && !!path.channel && !!path.message,
      queryFn: async ({ signal }) => requireData(await api.GET(
        '/workspaces/{workspace}/channels/{channel}/messages/{message}', { params: { path }, signal },
      )),
    })
  }))
}

export function useChatResponseTasks(workspace: Ref<string | undefined>, channel: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: workspace.value!, channel: channel.value! }
    return queryOptions({
      queryKey: chatKeys.tasks(path.workspace, path.channel),
      enabled: !!path.workspace && !!path.channel,
      refetchInterval: 3000,
      queryFn: async ({ signal }) => requireData(await api.GET(
        '/workspaces/{workspace}/channels/{channel}/response-tasks',
        { params: { path, query: { limit: 8 } }, signal },
      )),
    })
  }))
}

export function useChatStatus(workspace: Ref<string | undefined>, channel: Ref<string | undefined>, open: Ref<boolean>) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const id = workspace.value!
    const channelId = channel.value
    return queryOptions({
      queryKey: chatKeys.status(id, channelId),
      enabled: !!id && open.value,
      queryFn: async ({ signal }) => requireData(await api.GET('/workspaces/{workspace}/chat-status', {
        params: { path: { workspace: id }, query: { channel_id: channelId } }, signal,
      })),
    })
  }))
}

export function useChatApprovalCards(workspace: Ref<string | undefined>, channel: Ref<string | undefined>) {
  const { api } = useRuntime()
  return useQuery(computed(() => {
    const path = { workspace: workspace.value!, channel: channel.value! }
    return queryOptions({
      queryKey: chatKeys.approvals(path.workspace, path.channel),
      enabled: !!path.workspace && !!path.channel,
      refetchInterval: 3000,
      queryFn: ({ signal }) => listAll<components['schemas']['ChatApprovalCard']>(async cursor => requireData(await api.GET(
        '/workspaces/{workspace}/channels/{channel}/approval-cards',
        { params: { path, query: { cursor, limit: 50 } }, signal },
      ))),
    })
  }))
}
