import createClient from 'openapi-fetch'
import { useMutation, useQueryClient } from '@tanstack/vue-query'
import { onScopeDispose, ref, shallowRef, type Ref } from 'vue'
import { intentHeaders, requireData } from '@/api/client'
import { ApiError, isUnavailableResource } from '@/api/errors'
import type { components, paths } from '@/api/schema'

const replayableCommands = new Set(['run_routine', 'retry_telegram_delivery', 'replay_telegram_receipt'])

type Schemas = components['schemas']
type WithoutLaunch<T> = T extends { init_data: string } ? Omit<T, 'init_data'> : never
export type Command = WithoutLaunch<Schemas['TelegramCommand']>
export type PanelName = Schemas['TelegramPanelName']

/** The standalone entry sends the Telegram launch credential in the body and omits browser cookies. */
const api = createClient<paths>({
  baseUrl: '/api/v1',
  credentials: 'omit',
  cache: 'no-store',
  headers: { Accept: 'application/json' },
})
api.use({
  async onResponse({ response }) {
    if (!response.ok) throw await ApiError.from(response)
  },
})

/** A private query client is mounted by this entry. No auth material goes into query keys or storage. */
export function useTelegramMiniApp(initData: Ref<string>, workspace: Ref<string>) {
  const queries = useQueryClient()
  const key = ['telegram-mini-app'] as const
  const session = shallowRef<Schemas['TelegramContext'] | null>(null)
  const panelData = shallowRef<Schemas['TelegramPanel'] | null>(null)
  const workspaceOptions = shallowRef<Schemas['TelegramWorkspace'][]>([])
  const error = ref('')
  const loading = ref(false)
  const workspaceLoading = ref(false)
  let panelRequest = 0

  const command = useMutation({
    retry: false,
    gcTime: 0,
    mutationFn: async (body: Command) => {
      await api.POST('/telegram/mini-app/workspaces/{workspace}/commands', {
        params: { path: { workspace: workspace.value }, header: replayableCommands.has(body.command) ? intentHeaders() : undefined },
        body: { ...body, init_data: initData.value },
        parseAs: 'text',
      })
    },
  })

  function showError(reason: unknown) {
    error.value = reason instanceof ApiError
      ? reason.code === 'invalid_init_data' ? 'Open the Mini App from Telegram to refresh your signed launch data.' : reason.message
      : 'Could not reach OpenCompany.'
  }

  async function loadDiscovery() {
    workspaceLoading.value = true
    error.value = ''
    try {
      workspaceOptions.value = await queries.fetchQuery({
        queryKey: [...key, 'discovery'],
        retry: false,
        queryFn: async ({ signal }) => {
          const options: Schemas['TelegramWorkspace'][] = []
          let cursor: string | undefined
          do {
            const page: Schemas['TelegramWorkspacePage'] = requireData(await api.POST('/telegram/mini-app/workspaces', {
              body: { init_data: initData.value, cursor },
              signal,
            }))
            options.push(...page.data)
            cursor = page.meta.next_cursor ?? undefined
          } while (cursor)
          return options
        },
      })
    } catch (reason) { showError(reason) } finally { workspaceLoading.value = false }
  }

  async function loadContext() {
    const id = workspace.value
    loading.value = true
    error.value = ''
    session.value = panelData.value = null
    try {
      session.value = await queries.fetchQuery({
        queryKey: [...key, id, 'context'],
        retry: false,
        queryFn: async ({ signal }) => requireData(await api.POST('/telegram/mini-app/workspaces/{workspace}/context', {
          params: { path: { workspace: id } }, body: { init_data: initData.value }, signal,
        })),
      })
      return session.value
    } catch (reason) { showError(reason) } finally { loading.value = false }
  }

  async function loadPanel(panel: PanelName, target_id?: string) {
    const request = ++panelRequest
    const id = workspace.value
    loading.value = true
    error.value = ''
    panelData.value = null
    try {
      const result = await queries.fetchQuery({
        queryKey: [...key, id, 'panel', panel, target_id],
        retry: false,
        queryFn: async ({ signal }) => requireData(await api.POST('/telegram/mini-app/workspaces/{workspace}/panels/{panel}', {
          params: { path: { workspace: id, panel } }, body: { init_data: initData.value, target_id }, signal,
        })),
      })
      if (request === panelRequest) panelData.value = result
    } catch (reason) {
      if (request === panelRequest) {
        if (target_id && isUnavailableResource(reason)) {
          error.value = 'Item not found.'
        } else showError(reason)
      }
    } finally {
      if (request === panelRequest) loading.value = false
    }
  }

  async function execute(body: Command) {
    if (command.isPending.value) return false
    error.value = ''
    try {
      await command.mutateAsync(body)
      return true
    } catch (reason) {
      showError(reason)
      return false
    }
  }

  onScopeDispose(() => { void queries.cancelQueries({ queryKey: key }) })
  return { session, panelData, workspaceOptions, loading, workspaceLoading, actionLoading: command.isPending, error, loadDiscovery, loadContext, loadPanel, execute }
}
