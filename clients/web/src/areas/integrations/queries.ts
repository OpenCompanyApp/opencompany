import { requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

export const integrationKey = (workspace: string) => [...workspaceKey(workspace), 'integrations'] as const

export type ProviderKind = 'ai' | 'chat' | 'web'
export type Provider = components['schemas']['ProviderSettings']

export const providerPath = {
  ai: '/workspaces/{workspace}/ai-providers',
  chat: '/workspaces/{workspace}/chat-providers',
  web: '/workspaces/{workspace}/web-providers',
} as const

export function providerKind(category?: string): ProviderKind {
  return category === 'ai-models' ? 'ai' : category === 'web-providers' ? 'web' : 'chat'
}

export async function allPages<T>(load: (cursor?: string) => Promise<{ data: T[]; meta: { next_cursor: string | null } }>): Promise<T[]> {
  const rows: T[] = []
  let cursor: string | undefined
  do {
    const page = await load(cursor)
    rows.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
  } while (cursor)
  return rows
}

/** GETs for the directory and modals share an abortable workspace cache. */
export function useIntegrationQueries() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()

  function read<T>(key: readonly unknown[], load: (workspace: string, signal: AbortSignal) => Promise<T>) {
    const workspace = id.value
    if (!workspace) return Promise.reject(new Error('No workspace selected.'))
    return queries.fetchQuery({
      queryKey: [...integrationKey(workspace), ...key],
      queryFn: ({ signal }) => load(workspace, signal),
    })
  }

  return {
    providers: (kind: ProviderKind) => read(['providers', kind], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET(providerPath[kind], {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      })))),
    provider: (kind: ProviderKind, provider: string, account?: string) =>
      read(['provider', kind, provider, account], async (workspace, signal) => requireData(await api.GET(
        `${providerPath[kind]}/{provider}` as const, {
          params: { path: { workspace, provider }, query: { account } }, signal,
        },
      ))),
    accounts: (kind: ProviderKind, provider: string) => read(['accounts', kind, provider], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET(`${providerPath[kind]}/{provider}/accounts` as const, {
        params: { path: { workspace, provider }, query: { cursor, limit: 100 } }, signal,
      })))),
    mcpServers: () => read(['mcp-servers'], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/mcp-servers', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      })))),
    mcpServer: (server: string) => read(['mcp', server], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/mcp-servers/{server}', { params: { path: { workspace, server } }, signal },
    ))),
    gatewaySettings: () => read(['gateway'], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/ai-gateway/settings', { params: { path: { workspace } }, signal },
    ))),
    gatewayKeys: () => read(['gateway-keys'], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/ai-gateway/keys', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      })))),
    enabledModels: () => read(['agent-models'], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/agent-models', { params: { path: { workspace } }, signal },
    )).models),
    codex: () => read(['codex'], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/installation/codex/connection', { params: { path: { workspace } }, signal },
    ))),
    telegram: () => read(['telegram'], async (workspace, signal) => {
      const params = { path: { workspace } }
      const logParams = { ...params, query: { limit: 5 } }
      const [diagnostics, receipts, deliveries] = await Promise.all([
        api.GET('/workspaces/{workspace}/telegram/diagnostics', { params, signal }),
        api.GET('/workspaces/{workspace}/telegram/receipts', { params: logParams, signal }),
        api.GET('/workspaces/{workspace}/telegram/deliveries', { params: logParams, signal }),
      ])
      return {
        ...requireData(diagnostics),
        receipts: requireData(receipts).data,
        deliveries: requireData(deliveries).data,
      }
    }),
    memory: () => read(['memory'], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/memory/settings', { params: { path: { workspace } }, signal },
    ))),
    memorySummaryProviders: () => read(['memory-summary-providers'], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET('/workspaces/{workspace}/memory/summary-model-providers', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      })))),
    memoryModels: (kind: 'embedding' | 'reranking') => read(['memory-models', kind], (workspace, signal) =>
      allPages(async cursor => requireData(await api.GET(`/workspaces/{workspace}/${kind}-models` as const, {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      })))),
    ollama: () => read(['ollama'], async (workspace, signal) => requireData(await api.GET(
      '/workspaces/{workspace}/ollama/status', { params: { path: { workspace } }, signal },
    ))),
  }
}
